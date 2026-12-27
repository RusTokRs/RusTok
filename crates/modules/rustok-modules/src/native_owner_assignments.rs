//! Deployment-owned current native worker certificate and assignment registry.
//! This is an owner-only administrative boundary, never a worker RPC. Actual
//! lease/publication/qualification/admission transactions lock and re-read both
//! rows; preliminary certificate resolution does not confer authority.
use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ModuleCommandContext, ModuleStaticDistributionRole, NativeCandidateBuildAdmissionError,
    NativeCandidateLeaseAuthorizer, NativeCandidateLeaseError, NativeCandidateLeaseRequest,
    NativeReleaseAdmissionAuthorizer, NativeReleaseAdmissionCommand,
    NativeReleaseBundlePublicationAuthorizer, NativeReleaseQualificationAuthority,
    NativeReleaseQualificationAuthorizer, NativeReleaseQualificationCommand,
    NativeServerPublicationAuthority, NativeServerPublicationAuthorizer,
    NativeServerPublicationCommand, NativeServerPublicationError, NativeServerPublicationIntent,
    OciArtifactReference,
    backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope},
    native_candidate_admission::read_bound_source,
    native_candidate_lease::database_time_ms,
    trust::is_sha256_digest,
};

const LEASE: i32 = 1;
const SERVER: i32 = 2;
const QUALIFY: i32 = 4;
const SIGN_BUNDLE: i32 = 8;
const ADMIT_BUNDLE: i32 = 16;
const MASK: i32 = LEASE | SERVER | QUALIFY | SIGN_BUNDLE | ADMIT_BUNDLE;
const MAX_IDENTITY_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerPeerBinding {
    pub worker_id: Uuid,
    pub fingerprint: String,
    pub enabled: bool,
}
impl NativeOwnerPeerBinding {
    fn validate(&self) -> Result<(), NativeOwnerRegistryError> {
        if self.worker_id.is_nil() || !is_sha256_digest(&self.fingerprint) {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        Ok(())
    }
}

/// Independent action grants. Holding a lease cannot grant qualification,
/// signing, or admission. Revoking the lease bit fences every action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerGrants {
    pub lease: bool,
    pub server_publication: bool,
    pub qualification: bool,
    pub bundle_publication: bool,
    pub admission: bool,
}

impl NativeOwnerGrants {
    fn mask(self) -> i32 {
        (i32::from(self.lease) * LEASE)
            | (i32::from(self.server_publication) * SERVER)
            | (i32::from(self.qualification) * QUALIFY)
            | (i32::from(self.bundle_publication) * SIGN_BUNDLE)
            | (i32::from(self.admission) * ADMIT_BUNDLE)
    }
    fn from_mask(mask: i32) -> Result<Self, NativeOwnerRegistryError> {
        if !(0..=MASK).contains(&mask) {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        Ok(Self {
            lease: mask & LEASE != 0,
            server_publication: mask & SERVER != 0,
            qualification: mask & QUALIFY != 0,
            bundle_publication: mask & SIGN_BUNDLE != 0,
            admission: mask & ADMIT_BUNDLE != 0,
        })
    }
}

/// Reviewed assignment identity is immutable. Only the separate grant mask
/// and the peer's current certificate/enabled flag can change. A stale
/// provision replay never restores permissions or extends this deadline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerAssignmentIdentity {
    pub build_id: Uuid,
    pub lease_request_id: Uuid,
    pub publication_id: Uuid,
    pub context: ModuleCommandContext,
    pub expires_at_ms: i64,
    pub authority: NativeReleaseQualificationAuthority,
}

impl NativeOwnerAssignmentIdentity {
    fn validate(&self) -> Result<(), NativeOwnerRegistryError> {
        let authority = &self.authority;
        let publication = &authority.publication;
        let valid = |value: &str, max: usize| {
            !value.is_empty()
                && value.trim() == value
                && value.len() <= max
                && !value.chars().any(char::is_control)
        };
        if self.build_id.is_nil()
            || self.lease_request_id.is_nil()
            || self.publication_id.is_nil()
            || self.context.validate().is_err()
            || self.context.tenant_id.is_some()
            || self.expires_at_ms <= 0
            || publication.worker_id.is_nil()
            || !valid(&publication.policy_revision, 128)
            || !valid(&publication.signer_identity, 256)
            || !valid(&publication.target, 128)
            || !valid(&authority.policy_revision, 128)
            || !valid(&authority.reviewer_identity, 256)
            || ![
                &publication.source_lock_digest,
                &publication.toolchain_digest,
                &publication.publisher_config_digest,
                &authority.expected_build_inputs_digest,
            ]
            .iter()
            .all(|value| is_sha256_digest(value))
            || (OciArtifactReference {
                registry: publication.registry.clone(),
                repository: publication.repository.clone(),
                digest: format!("sha256:{}", "0".repeat(64)),
            })
            .validate()
            .is_err()
            || authority.required_roles.is_empty()
            || authority.required_roles.len() > 6
            || authority
                .required_roles
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != authority.required_roles.len()
        {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        Ok(())
    }

    fn lease_request(&self) -> NativeCandidateLeaseRequest {
        NativeCandidateLeaseRequest {
            build_id: self.build_id,
            request_id: self.lease_request_id,
        }
    }
    fn matches_release(&self, command: &NativeReleaseQualificationCommand) -> bool {
        command.build_id == self.build_id
            && command.publication_id == self.publication_id
            && command.context == self.context
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerAssignment {
    pub identity: NativeOwnerAssignmentIdentity,
    pub grants: NativeOwnerGrants,
}

#[derive(Debug, Error)]
pub enum NativeOwnerRegistryError {
    #[error("native owner peer or assignment is invalid")]
    Invalid,
    #[error("native owner peer or assignment is not currently authorized")]
    Denied,
    #[error("native owner identity or expected current grant changed")]
    Conflict,
    #[error(transparent)]
    Source(#[from] NativeCandidateBuildAdmissionError),
    #[error(transparent)]
    Clock(#[from] NativeCandidateLeaseError),
    #[error("native owner authorization store is unavailable: {0}")]
    Store(#[from] DbErr),
}

impl From<NativeOwnerRegistryError> for NativeCandidateLeaseError {
    fn from(error: NativeOwnerRegistryError) -> Self {
        match error {
            NativeOwnerRegistryError::Store(error) => Self::Store(error),
            NativeOwnerRegistryError::Clock(error) => error,
            _ => Self::Unauthorized,
        }
    }
}
impl From<NativeOwnerRegistryError> for NativeServerPublicationError {
    fn from(error: NativeOwnerRegistryError) -> Self {
        match error {
            NativeOwnerRegistryError::Store(error) => Self::Store(error),
            NativeOwnerRegistryError::Clock(error) => Self::Lease(error),
            _ => Self::Unauthorized,
        }
    }
}

#[derive(Clone)]
pub struct NativeOwnerAuthorityRegistry {
    db: DatabaseConnection,
}

impl NativeOwnerAuthorityRegistry {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    async fn transaction(&self) -> Result<DatabaseTransaction, NativeOwnerRegistryError> {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        Ok(tx)
    }

    /// Refuse to start a deployment listener on an unmigrated owner database.
    /// Read only schema shape; never create tables or grants on startup.
    pub async fn validate_ready(&self) -> Result<(), NativeOwnerRegistryError> {
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        for sql in [
            "SELECT worker_id,fingerprint,enabled FROM module_native_owner_peers LIMIT 0",
            "SELECT build_id,worker_id,lease_request_id,publication_id,release_request_id,expires_at_ms,identity_json,grant_mask FROM module_native_owner_assignments LIMIT 0",
            "SELECT build_id,input_json FROM module_native_candidate_build_inputs LIMIT 0",
            "SELECT build_id,receipt_json FROM module_native_server_publications LIMIT 0",
            "SELECT build_id,intent_json,authority_json FROM module_native_server_publication_intents LIMIT 0",
            "SELECT build_id,command_json,authority_json,payload_json,payload_digest FROM module_native_release_bundle_intents LIMIT 0",
            "SELECT build_id,receipt_json FROM module_native_release_admissions LIMIT 0",
            "SELECT installation_id,grant_json,enabled FROM module_native_release_install_grants LIMIT 0",
        ] {
            tx.query_all_raw(Statement::from_string(backend.db_backend(), sql))
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Trusted operator provision only. No ON UPDATE or implicit reenabling.
    pub async fn register_peer(
        &self,
        peer: NativeOwnerPeerBinding,
    ) -> Result<NativeOwnerPeerBinding, NativeOwnerRegistryError> {
        peer.validate()?;
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        if let Some(stored) = lock_peer(&tx, backend, PeerKey::Worker(peer.worker_id)).await? {
            if stored != peer {
                return Err(NativeOwnerRegistryError::Conflict);
            }
            tx.commit().await?;
            return Ok(stored);
        }
        let p = |n| backend.placeholder(n);
        tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_native_owner_peers (worker_id,fingerprint,enabled) VALUES ({},{},{}) ON CONFLICT DO NOTHING", p(1),p(2),p(3)),
            [peer.worker_id.to_string().into(),peer.fingerprint.clone().into(),i32::from(peer.enabled).into()])).await?;
        let stored = lock_peer(&tx, backend, PeerKey::Worker(peer.worker_id))
            .await?
            .ok_or(NativeOwnerRegistryError::Conflict)?;
        if stored != peer {
            return Err(NativeOwnerRegistryError::Conflict);
        }
        tx.commit().await?;
        Ok(stored)
    }

    /// Exact current-certificate rotation or enable/disable. Existing
    /// in-flight transactions hold the peer lock through settlement.
    pub async fn change_peer(
        &self,
        expected: NativeOwnerPeerBinding,
        desired: NativeOwnerPeerBinding,
    ) -> Result<NativeOwnerPeerBinding, NativeOwnerRegistryError> {
        expected.validate()?;
        desired.validate()?;
        if expected.worker_id != desired.worker_id {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        let stored = lock_peer(&tx, backend, PeerKey::Worker(expected.worker_id))
            .await?
            .ok_or(NativeOwnerRegistryError::Denied)?;
        if stored != desired {
            if stored != expected {
                return Err(NativeOwnerRegistryError::Conflict);
            }
            let p = |n| backend.placeholder(n);
            tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
                format!("UPDATE module_native_owner_peers SET fingerprint={},enabled={} WHERE worker_id={}",p(1),p(2),p(3)),
                [desired.fingerprint.clone().into(), i32::from(desired.enabled).into(),desired.worker_id.to_string().into()])).await?;
        }
        tx.commit().await?;
        Ok(desired)
    }

    /// Provision one reviewed assignment against the actual admitted source.
    /// Exact replay returns current grants without regranting them.
    pub async fn assign(
        &self,
        assignment: NativeOwnerAssignment,
    ) -> Result<NativeOwnerAssignment, NativeOwnerRegistryError> {
        assignment.identity.validate()?;
        let identity = &assignment.identity;
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        let peer = lock_peer(
            &tx,
            backend,
            PeerKey::Worker(identity.authority.publication.worker_id),
        )
        .await?
        .ok_or(NativeOwnerRegistryError::Denied)?;
        if let Some(stored) = lock_assignment(&tx, backend, identity.build_id).await? {
            if stored.identity != *identity {
                return Err(NativeOwnerRegistryError::Conflict);
            }
            tx.commit().await?;
            return Ok(stored);
        }
        if !peer.enabled || database_time_ms(&tx, backend).await? >= identity.expires_at_ms {
            return Err(NativeOwnerRegistryError::Denied);
        }
        let source = read_bound_source(&tx, identity.build_id, true).await?;
        let plan = source.release_input().execution_plan();
        crate::native_server_build_cargo_args(plan, &identity.authority.publication.target)
            .map_err(|_| NativeOwnerRegistryError::Invalid)?;
        for role in &identity.authority.required_roles {
            let feature = match role {
                ModuleStaticDistributionRole::AdminSsr => Some("embed-admin"),
                ModuleStaticDistributionRole::StorefrontSsr => Some("embed-storefront"),
                _ => None,
            };
            if feature.is_some_and(|feature| !plan.cargo_features.iter().any(|f| f == feature)) {
                return Err(NativeOwnerRegistryError::Invalid);
            }
        }
        let json =
            serde_json::to_string(identity).map_err(|_| NativeOwnerRegistryError::Invalid)?;
        if json.len() > MAX_IDENTITY_BYTES {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        let args = (1..=8)
            .map(|n| backend.placeholder(n))
            .collect::<Vec<_>>()
            .join(", ");
        tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_native_owner_assignments (build_id,worker_id,lease_request_id,publication_id,release_request_id,expires_at_ms,identity_json,grant_mask) VALUES ({args}) ON CONFLICT DO NOTHING"),
            [identity.build_id.to_string().into(),peer.worker_id.to_string().into(),identity.lease_request_id.to_string().into(),
            identity.publication_id.to_string().into(),identity.context.idempotency_key.to_string().into(),identity.expires_at_ms.into(),json.into(),
            assignment.grants.mask().into()])).await?;
        let stored = lock_assignment(&tx, backend, identity.build_id)
            .await?
            .ok_or(NativeOwnerRegistryError::Conflict)?;
        if stored.identity != *identity {
            return Err(NativeOwnerRegistryError::Conflict);
        }
        tx.commit().await?;
        Ok(stored)
    }

    /// Explicit compare-and-set on the independent action grants. Never
    /// modifies assignment context, expiry or any immutable publication.
    pub async fn change_grants(
        &self,
        build_id: Uuid,
        expected: NativeOwnerGrants,
        desired: NativeOwnerGrants,
    ) -> Result<NativeOwnerAssignment, NativeOwnerRegistryError> {
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        let mut stored = lock_assignment(&tx, backend, build_id)
            .await?
            .ok_or(NativeOwnerRegistryError::Denied)?;
        if stored.grants != desired {
            if stored.grants != expected {
                return Err(NativeOwnerRegistryError::Conflict);
            }
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_native_owner_assignments SET grant_mask={} WHERE build_id={}",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                [desired.mask().into(), build_id.to_string().into()],
            ))
            .await?;
            stored.grants = desired;
        }
        tx.commit().await?;
        Ok(stored)
    }

    /// Preliminary scope from actual authenticated leaf, then discard the
    /// transaction. The returned authorizer rechecks both rows in every
    /// owner transaction; it is never a cached authorization verdict.
    pub async fn resolve(
        &self,
        fingerprint: &str,
    ) -> Result<NativeOwnerAssignmentAuthorizer, NativeOwnerRegistryError> {
        if !is_sha256_digest(fingerprint) {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        let tx = self.transaction().await?;
        let backend = backend(&tx)?;
        let peer = lock_peer(&tx, backend, PeerKey::Fingerprint(fingerprint))
            .await?
            .ok_or(NativeOwnerRegistryError::Denied)?;
        if !peer.enabled {
            return Err(NativeOwnerRegistryError::Denied);
        }
        tx.commit().await?;
        Ok(NativeOwnerAssignmentAuthorizer { peer })
    }

    /// Preliminary host-selected audit context; actual authorization repeats
    /// the same assignment and compares every field inside owner transactions.
    pub async fn release_context(
        &self,
        fingerprint: &str,
        build_id: Uuid,
        publication_id: Uuid,
        release_request_id: Uuid,
    ) -> Result<ModuleCommandContext, NativeOwnerRegistryError> {
        let authorizer = self.resolve(fingerprint).await?;
        let tx = self.transaction().await?;
        let assignment = authorizer.current(&tx, build_id, LEASE | QUALIFY).await?;
        if assignment.identity.publication_id != publication_id
            || assignment.identity.context.idempotency_key != release_request_id
        {
            return Err(NativeOwnerRegistryError::Denied);
        }
        tx.commit().await?;
        Ok(assignment.identity.context)
    }
}

fn backend(tx: &DatabaseTransaction) -> Result<SupportedBackend, NativeOwnerRegistryError> {
    Ok(SupportedBackend::new(tx.get_database_backend()).map_err(DbErr::from)?)
}

enum PeerKey<'a> {
    Worker(Uuid),
    Fingerprint(&'a str),
}

async fn lock_peer(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    key: PeerKey<'_>,
) -> Result<Option<NativeOwnerPeerBinding>, NativeOwnerRegistryError> {
    let (column, value) = match key {
        PeerKey::Worker(id) => ("worker_id", id.to_string()),
        PeerKey::Fingerprint(fingerprint) => ("fingerprint", fingerprint.to_owned()),
    };
    let p = backend.placeholder(1);
    // SQLite reserves the sole writer before reading; no stale snapshot can
    // be upgraded and settled after a credential/permission withdrawal.
    if backend == SupportedBackend::Sqlite {
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE module_native_owner_peers SET enabled=enabled WHERE {column}={p}"),
            [value.clone().into()],
        ))
        .await?;
    }
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT worker_id,fingerprint,enabled FROM module_native_owner_peers WHERE {column}={p}{lock}"),
        [value.into()])).await?;
    row.map(|row| {
        let peer = NativeOwnerPeerBinding {
            worker_id: Uuid::parse_str(&row.try_get::<String>("", "worker_id")?)
                .map_err(|_| NativeOwnerRegistryError::Invalid)?,
            fingerprint: row.try_get("", "fingerprint")?,
            enabled: match row.try_get::<i32>("", "enabled")? {
                0 => false,
                1 => true,
                _ => return Err(NativeOwnerRegistryError::Invalid),
            },
        };
        peer.validate()?;
        Ok(peer)
    })
    .transpose()
}

async fn lock_assignment(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    build_id: Uuid,
) -> Result<Option<NativeOwnerAssignment>, NativeOwnerRegistryError> {
    let p = backend.placeholder(1);
    if backend == SupportedBackend::Sqlite {
        tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("UPDATE module_native_owner_assignments SET grant_mask=grant_mask WHERE build_id={p}"),
            [build_id.to_string().into()])).await?;
    }
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT worker_id,lease_request_id,publication_id,release_request_id,expires_at_ms,identity_json,grant_mask FROM module_native_owner_assignments WHERE build_id={p}{lock}"),
        [build_id.to_string().into()])).await?;
    row.map(|row| {
        let json: String = row.try_get("", "identity_json")?;
        if json.len() > MAX_IDENTITY_BYTES {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        let identity: NativeOwnerAssignmentIdentity =
            serde_json::from_str(&json).map_err(|_| NativeOwnerRegistryError::Invalid)?;
        identity.validate()?;
        if identity.build_id != build_id
            || identity.authority.publication.worker_id.to_string()
                != row.try_get::<String>("", "worker_id")?
            || identity.lease_request_id.to_string()
                != row.try_get::<String>("", "lease_request_id")?
            || identity.publication_id.to_string() != row.try_get::<String>("", "publication_id")?
            || identity.context.idempotency_key.to_string()
                != row.try_get::<String>("", "release_request_id")?
            || identity.expires_at_ms != row.try_get::<i64>("", "expires_at_ms")?
        {
            return Err(NativeOwnerRegistryError::Invalid);
        }
        Ok(NativeOwnerAssignment {
            identity,
            grants: NativeOwnerGrants::from_mask(row.try_get("", "grant_mask")?)?,
        })
    })
    .transpose()
}

/// Cannot be fabricated by a worker: constructed only from registry scope.
pub struct NativeOwnerAssignmentAuthorizer {
    peer: NativeOwnerPeerBinding,
}
impl NativeOwnerAssignmentAuthorizer {
    pub fn worker_id(&self) -> Uuid {
        self.peer.worker_id
    }

    async fn current(
        &self,
        tx: &DatabaseTransaction,
        build_id: Uuid,
        required: i32,
    ) -> Result<NativeOwnerAssignment, NativeOwnerRegistryError> {
        let backend = backend(tx)?;
        // Lock order: peer -> assignment -> existing candidate/source fences.
        let peer = lock_peer(tx, backend, PeerKey::Worker(self.peer.worker_id))
            .await?
            .ok_or(NativeOwnerRegistryError::Denied)?;
        if !peer.enabled || peer != self.peer {
            return Err(NativeOwnerRegistryError::Denied);
        }
        let assignment = lock_assignment(tx, backend, build_id)
            .await?
            .ok_or(NativeOwnerRegistryError::Denied)?;
        if assignment.identity.authority.publication.worker_id != peer.worker_id
            || assignment.grants.mask() & required != required
            || database_time_ms(tx, backend).await? >= assignment.identity.expires_at_ms
        {
            return Err(NativeOwnerRegistryError::Denied);
        }
        Ok(assignment)
    }

    async fn release(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
        required: i32,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        let assignment = self
            .current(tx, command.build_id, LEASE | QUALIFY | required)
            .await?;
        if !assignment.identity.matches_release(command) {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(assignment.identity.authority)
    }
}
#[async_trait]
impl NativeCandidateLeaseAuthorizer for NativeOwnerAssignmentAuthorizer {
    async fn authorize_native_candidate_lease(
        &self,
        tx: &DatabaseTransaction,
        request: &NativeCandidateLeaseRequest,
    ) -> Result<Uuid, NativeCandidateLeaseError> {
        let assignment = self.current(tx, request.build_id, LEASE).await?;
        if assignment.identity.lease_request() != *request {
            return Err(NativeCandidateLeaseError::Unauthorized);
        }
        Ok(self.peer.worker_id)
    }
}
#[async_trait]
impl NativeServerPublicationAuthorizer for NativeOwnerAssignmentAuthorizer {
    async fn authorize_publication_intent(
        &self,
        tx: &DatabaseTransaction,
        intent: &NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        let assignment = self
            .current(tx, intent.lease_request.build_id, LEASE | SERVER)
            .await?;
        let identity = assignment.identity;
        let publication = &identity.authority.publication;
        if identity.lease_request() != intent.lease_request
            || identity.publication_id != intent.publication_id
            || publication.policy_revision != intent.policy_revision
            || publication.registry != intent.registry
            || publication.repository != intent.repository
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(identity.authority.publication)
    }

    async fn authorize_publication(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        let assignment = self
            .current(tx, command.lease_request.build_id, LEASE | SERVER)
            .await?;
        let identity = assignment.identity;
        let publication = &identity.authority.publication;
        if identity.lease_request() != command.lease_request
            || identity.publication_id != command.publication_id
            || publication.policy_revision != command.policy_revision
            || publication.registry != command.artifact.registry
            || publication.repository != command.artifact.repository
            || publication.registry != command.signature.registry
            || publication.repository != command.signature.repository
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(identity.authority.publication)
    }
}
#[async_trait]
impl NativeReleaseQualificationAuthorizer for NativeOwnerAssignmentAuthorizer {
    async fn authorize_qualification(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.release(tx, command, 0).await
    }
}
#[async_trait]
impl NativeReleaseBundlePublicationAuthorizer for NativeOwnerAssignmentAuthorizer {
    async fn authorize_bundle_publication(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.release(tx, command, SIGN_BUNDLE).await
    }
}
#[async_trait]
impl NativeReleaseAdmissionAuthorizer for NativeOwnerAssignmentAuthorizer {
    async fn authorize_admission(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.release(tx, &command.qualification, ADMIT_BUNDLE).await
    }
}
