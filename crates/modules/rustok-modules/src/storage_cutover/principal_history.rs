//! Authenticated, immutable historical AWS role inventory.
//! No provider operation or credential is performed here.
use super::{ArtifactStorageCutoverService, aws_sts, conflict, principal_purpose, store_error};
use crate::{ModuleInstallationError, backend::SupportedBackend};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, Statement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

const MAX_ENTRIES: usize = 4096;
const MAX_MANIFEST: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwsStoragePrincipalHistoryPurpose {
    Legacy,
    Generation,
    GenerationIssuer,
    RestoreCleanup,
    RestoreIssuer,
}
impl AwsStoragePrincipalHistoryPurpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Generation => "generation",
            Self::GenerationIssuer => "generation_issuer",
            Self::RestoreCleanup => "restore_cleanup",
            Self::RestoreIssuer => "restore_issuer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsStoragePrincipalHistoryEntry {
    pub account: String,
    pub role_id: String,
    pub purpose: AwsStoragePrincipalHistoryPurpose,
    /// Explicitly reviewed eligibility, never inferred from historical use.
    pub dispatch_allowed: bool,
}

impl AwsStoragePrincipalHistoryEntry {
    pub fn identity_digest(&self) -> Result<String, ModuleInstallationError> {
        if self.account.len() != 12
            || !self.account.bytes().all(|b| b.is_ascii_digit())
            || !aws_sts::valid_role_id(&self.role_id)
        {
            return Err(conflict("invalid historical AWS role identity"));
        }
        Ok(aws_sts::role_identity_digest(&self.account, &self.role_id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsStoragePrincipalHistory {
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub entries: Vec<AwsStoragePrincipalHistoryEntry>,
}

/// Host must authenticate the complete platform-wide historical and planned
/// role inventory, canonical mappings of old commitments, dispatch eligibility,
/// retirement, exclusive administration and prior issuer/credential exclusion.
/// Assertions, a caller role or IAM readback alone are insufficient.
#[async_trait::async_trait]
pub trait AwsStoragePrincipalHistoryAuthorizer: Send + Sync {
    async fn authorize_history_on(
        &self,
        _transaction: &DatabaseTransaction,
        _request: &AwsStoragePrincipalHistory,
    ) -> Result<(), ModuleInstallationError> {
        Err(conflict("storage principal history authorization required"))
    }
}

struct Prepared {
    manifest: String,
    allowed: String,
    entries: BTreeMap<String, AwsStoragePrincipalHistoryEntry>,
}

fn prepare(request: &AwsStoragePrincipalHistory) -> Result<Prepared, ModuleInstallationError> {
    if request.evidence_id.is_nil()
        || request.attestor_id.is_nil()
        || !crate::installation::valid_digest(&request.evidence_digest)
        || request.entries.len() > MAX_ENTRIES
    {
        return Err(conflict("invalid storage principal history"));
    }
    let mut entries = BTreeMap::new();
    let mut allowed = BTreeMap::new();
    for entry in &request.entries {
        let digest = entry.identity_digest()?;
        if entry.dispatch_allowed && entry.purpose == AwsStoragePrincipalHistoryPurpose::Legacy {
            return Err(conflict("legacy principal cannot dispatch"));
        }
        if entries.insert(digest.clone(), entry.clone()).is_some() {
            return Err(conflict("duplicate historical role identity"));
        }
        if entry.dispatch_allowed {
            allowed.insert(digest, entry.purpose.as_str());
        }
    }
    // Stable exact replay regardless of inventory input ordering.
    let mut normalized = request.clone();
    normalized.entries = entries.values().cloned().collect();
    let manifest = serde_json::to_string(&normalized).map_err(store_error)?;
    let allowed = serde_json::to_string(&allowed).map_err(store_error)?;
    if manifest.len() > MAX_MANIFEST || allowed.len() > MAX_MANIFEST {
        return Err(conflict("storage principal history exceeds bound"));
    }
    Ok(Prepared {
        manifest,
        allowed,
        entries,
    })
}

pub(super) fn history_request_digest(
    request: &AwsStoragePrincipalHistory,
) -> Result<String, ModuleInstallationError> {
    Ok(crate::installation::sha256_digest(
        prepare(request)?.manifest.as_bytes(),
    ))
}

async fn persist_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    prepared: Prepared,
) -> Result<(), ModuleInstallationError> {
    // Use the same lock order as incremental changes, including the
    // independent review boundary. No concurrent CAS or IAM change may
    // establish a conflicting historical fact during the seal.
    lock_changes_on(tx, backend, true)
        .await
        .map_err(store_error)?;
    if let Some(row)=tx.query_one_raw(Statement::from_string(backend.db_backend(),
        "SELECT manifest_json,allowed_json FROM module_artifact_storage_principal_history WHERE singleton=1"))
        .await.map_err(store_error)?
    {
        if row.try_get::<String>("","manifest_json").map_err(store_error)?==prepared.manifest
            && row.try_get::<String>("","allowed_json").map_err(store_error)?==prepared.allowed
        {return Ok(());}
        return Err(conflict("storage principal history already sealed"));
    }
    let rows=tx.query_all_raw(Statement::from_string(backend.db_backend(),
        format!("SELECT identity_digest,purpose FROM module_artifact_storage_principal_purposes LIMIT {}",MAX_ENTRIES+1)))
        .await.map_err(store_error)?;
    if rows.len() > MAX_ENTRIES {
        return Err(conflict(
            "existing storage principal inventory exceeds bound",
        ));
    }
    for row in rows {
        let id: String = row.try_get("", "identity_digest").map_err(store_error)?;
        let kind: String = row.try_get("", "purpose").map_err(store_error)?;
        if prepared.entries.get(&id).map(|e| e.purpose.as_str()) != Some(kind.as_str()) {
            return Err(conflict(
                "historical inventory omits or conflicts with registered principal",
            ));
        }
    }
    // Retired CAS registrations remain permanent but may not be eligible.
    let retired=tx.query_all_raw(Statement::from_string(backend.db_backend(),
        format!("SELECT p.identity_digest FROM module_artifact_storage_principals p
            JOIN module_artifact_storage_principal_retirements r ON r.principal_id=p.principal_id LIMIT {}",MAX_ENTRIES+1)))
        .await.map_err(store_error)?;
    if retired.len() > MAX_ENTRIES {
        return Err(conflict("retirement inventory exceeds bound"));
    }
    for row in retired {
        let id: String = row.try_get("", "identity_digest").map_err(store_error)?;
        if prepared
            .entries
            .get(&id)
            .is_none_or(|entry| entry.dispatch_allowed)
        {
            return Err(conflict("retired principal cannot dispatch"));
        }
    }
    for (identity, entry) in &prepared.entries {
        principal_purpose::claim(tx, backend, identity, entry.purpose.as_str())
            .await
            .map_err(store_error)?;
    }
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_storage_principal_history
            (singleton,manifest_json,allowed_json,recorded_at) VALUES(1,{},{},{})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.lease_now_sql()
            ),
            vec![prepared.manifest.into(), prepared.allowed.into()],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(store_error("principal history not sealed"));
    }
    Ok(())
}

impl ArtifactStorageCutoverService {
    /// Offline owner-only import. The attestor verifies every entry and the
    /// completeness boundary before committing. Exact replay reauthorizes.
    pub async fn import_aws_storage_principal_history(
        &self,
        request: AwsStoragePrincipalHistory,
        authorizer: &dyn AwsStoragePrincipalHistoryAuthorizer,
    ) -> Result<(), ModuleInstallationError> {
        let prepared = prepare(&request)?;
        let (tx, backend) = self.transaction().await?;
        lock_changes_on(&tx, backend, true)
            .await
            .map_err(store_error)?;
        authorizer.authorize_history_on(&tx, &request).await?;
        persist_on(&tx, backend, prepared).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(())
    }
}

/// Independently authenticated change to the immutable role inventory.
/// Admission requires a never-classified RoleId; revocation is local and permanent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsStoragePrincipalChange {
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub account: String,
    pub role_id: String,
    pub purpose: AwsStoragePrincipalHistoryPurpose,
    pub action: AwsStoragePrincipalChangeAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwsStoragePrincipalChangeAction {
    Admit,
    Revoke,
}

impl AwsStoragePrincipalChangeAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Admit => "admit",
            Self::Revoke => "revoke",
        }
    }
}

/// A distinct trusted host port, fail closed by default. Verify the exact
/// evidence, immutable identity, exclusive administration, prior sessions
/// and replacement provider fences. No caller assertion grants authority.
#[async_trait::async_trait]
pub trait AwsStoragePrincipalChangeAuthorizer: Send + Sync {
    async fn authorize_change_on(
        &self,
        _transaction: &DatabaseTransaction,
        _request: &AwsStoragePrincipalChange,
    ) -> Result<(), ModuleInstallationError> {
        Err(conflict("storage principal change authorization required"))
    }
}

async fn lock_changes_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    writer: bool,
) -> Result<(), DbErr> {
    principal_purpose::visibility(tx, backend).await?;
    if backend == SupportedBackend::Postgres {
        let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
            "SELECT row_security_active('module_artifact_storage_principal_history'::regclass)
                OR row_security_active('module_artifact_storage_principal_changes'::regclass) AS incomplete"))
            .await?.ok_or_else(|| DbErr::Custom("history visibility unavailable".into()))?;
        if row.try_get::<bool>("", "incomplete")? {
            return Err(DbErr::Custom("history visibility incomplete".into()));
        }
        let sql = if writer {
            "LOCK TABLE module_artifact_storage_principal_changes IN SHARE ROW EXCLUSIVE MODE NOWAIT"
        } else {
            "LOCK TABLE module_artifact_storage_principal_changes IN SHARE MODE NOWAIT"
        };
        tx.execute_unprepared(sql).await?;
        if writer {
            // The registry mirror and local retirement also change the
            // eligibility boundary. Freeze them before independent review.
            tx.execute_unprepared("LOCK TABLE module_artifact_storage_principals, module_artifact_storage_principal_retirements, module_artifact_storage_principal_purposes IN SHARE ROW EXCLUSIVE MODE NOWAIT").await?;
        }
    }
    Ok(())
}

fn change_identity(request: &AwsStoragePrincipalChange) -> Result<String, ModuleInstallationError> {
    if request.evidence_id.is_nil()
        || request.attestor_id.is_nil()
        || !crate::installation::valid_digest(&request.evidence_digest)
        || request.purpose == AwsStoragePrincipalHistoryPurpose::Legacy
    {
        return Err(conflict("invalid storage principal change"));
    }
    AwsStoragePrincipalHistoryEntry {
        account: request.account.clone(),
        role_id: request.role_id.clone(),
        purpose: request.purpose,
        dispatch_allowed: false,
    }
    .identity_digest()
}

fn change_manifest(request: &AwsStoragePrincipalChange) -> Result<String, ModuleInstallationError> {
    change_identity(request)?;
    let manifest = serde_json::to_string(request).map_err(store_error)?;
    if manifest.len() > 4096 {
        return Err(conflict("storage principal change exceeds bound"));
    }
    Ok(manifest)
}

pub(super) fn change_request_digest(
    request: &AwsStoragePrincipalChange,
) -> Result<String, ModuleInstallationError> {
    Ok(crate::installation::sha256_digest(
        change_manifest(request)?.as_bytes(),
    ))
}

async fn persist_change_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &AwsStoragePrincipalChange,
) -> Result<(), ModuleInstallationError> {
    let identity = change_identity(request)?;
    let manifest = change_manifest(request)?;
    lock_changes_on(tx, backend, true)
        .await
        .map_err(store_error)?;
    let p = backend.placeholder_prefix();
    if let Some(row) = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT manifest_json FROM module_artifact_storage_principal_changes WHERE evidence_id={p}1"),
        vec![backend.uuid_value(request.evidence_id)])).await.map_err(store_error)? {
        if row.try_get::<String>("", "manifest_json").map_err(store_error)? == manifest {
            return Ok(());
        }
        return Err(conflict("storage principal change evidence already used"));
    }
    if tx
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT 1 FROM module_artifact_storage_principal_history WHERE singleton=1",
        ))
        .await
        .map_err(store_error)?
        .is_none()
    {
        return Err(conflict("storage principal history must be sealed first"));
    }
    if request.action == AwsStoragePrincipalChangeAction::Admit {
        if tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("SELECT 1 FROM module_artifact_storage_principal_purposes WHERE identity_digest={p}1"),
            vec![identity.clone().into()])).await.map_err(store_error)?.is_some() {
            return Err(conflict("storage principal admission requires a new immutable role"));
        }
    } else if !allowed_on(tx, backend, &identity, request.purpose.as_str())
        .await
        .map_err(store_error)?
    {
        return Err(conflict("storage principal is not currently eligible"));
    }
    let result = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_storage_principal_changes
            (evidence_id,identity_digest,purpose,action,manifest_json,recorded_at)
            VALUES({p}1,{p}2,{p}3,{p}4,{p}5,{})",
                backend.lease_now_sql()
            ),
            vec![
                backend.uuid_value(request.evidence_id),
                identity.clone().into(),
                request.purpose.as_str().into(),
                request.action.as_str().into(),
                manifest.into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if result.rows_affected() != 1 {
        return Err(store_error("storage principal change not recorded"));
    }
    if request.action == AwsStoragePrincipalChangeAction::Admit {
        // A new admission must create the purpose, not reuse a concurrent
        // registration. The deferred FK is satisfied in this transaction.
        let claimed = tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose) VALUES({p}1,{p}2)"),
            vec![identity.into(),request.purpose.as_str().into()])).await.map_err(store_error)?;
        if claimed.rows_affected() != 1 {
            return Err(store_error("new storage role purpose not recorded"));
        }
    }
    Ok(())
}

impl ArtifactStorageCutoverService {
    /// Offline owner only; exact replay reauthorizes and cannot reactivate a role.
    pub async fn change_aws_storage_principal(
        &self,
        request: AwsStoragePrincipalChange,
        authorizer: &dyn AwsStoragePrincipalChangeAuthorizer,
    ) -> Result<(), ModuleInstallationError> {
        // Validate bounded owner input before calling an external reviewer.
        change_manifest(&request)?;
        let (tx, backend) = self.transaction().await?;
        lock_changes_on(&tx, backend, true)
            .await
            .map_err(store_error)?;
        authorizer.authorize_change_on(&tx, &request).await?;
        persist_change_on(&tx, backend, &request).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(())
    }
}

pub(super) async fn require_allowed_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    identity: &str,
    purpose: &str,
) -> Result<(), DbErr> {
    if !allowed_on(tx, backend, identity, purpose).await? {
        return Err(DbErr::Custom(
            "authenticated storage principal inventory does not permit dispatch".into(),
        ));
    }
    Ok(())
}

pub(super) async fn allowed_on(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    identity: &str,
    purpose: &str,
) -> Result<bool, DbErr> {
    if !crate::installation::valid_digest(identity) {
        return Err(DbErr::Custom("invalid role identity".into()));
    }
    lock_changes_on(tx, backend, false).await?;
    let a = backend.placeholder(1);
    let b = backend.placeholder(2);
    let member = match backend {
        SupportedBackend::Postgres => {
            format!("jsonb_extract_path_text(h.allowed_json::jsonb,p.identity_digest)={b}")
        }
        SupportedBackend::Sqlite => format!(
            "EXISTS(SELECT 1 FROM json_each(h.allowed_json)
            WHERE key=p.identity_digest AND type='text' AND value={b})"
        ),
    };
    Ok(tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT 1 FROM module_artifact_storage_principal_history h
            JOIN module_artifact_storage_principal_purposes p ON p.identity_digest={a}
            WHERE h.singleton=1 AND p.purpose={b}
            AND ({member} OR EXISTS(SELECT 1 FROM module_artifact_storage_principal_changes c
                WHERE c.identity_digest=p.identity_digest AND c.purpose=p.purpose AND c.action='admit'))
            AND NOT EXISTS(SELECT 1 FROM module_artifact_storage_principal_changes c
                WHERE c.identity_digest=p.identity_digest AND c.action='revoke')
            AND NOT EXISTS(SELECT 1 FROM module_artifact_storage_principals registered
                JOIN module_artifact_storage_principal_retirements retired ON retired.principal_id=registered.principal_id
                WHERE registered.identity_digest=p.identity_digest)"),
        vec![identity.to_owned().into(),purpose.to_owned().into()]
    )).await?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::SchemaManager;

    fn entry(
        role: &str,
        purpose: AwsStoragePrincipalHistoryPurpose,
        allowed: bool,
    ) -> AwsStoragePrincipalHistoryEntry {
        AwsStoragePrincipalHistoryEntry {
            account: "123456789012".into(),
            role_id: format!("AROA{}", role.repeat(16)),
            purpose,
            dispatch_allowed: allowed,
        }
    }

    #[tokio::test]
    async fn history_gate_covers_old_roles_and_never_grants_implicit_eligibility() {
        use AwsStoragePrincipalHistoryPurpose::*;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE module_artifact_storage_principals(principal_id TEXT PRIMARY KEY,identity_digest TEXT UNIQUE,purpose TEXT);
            CREATE TABLE module_artifact_storage_principal_retirements(principal_id TEXT PRIMARY KEY)").await.unwrap();
        let legacy = entry("A", Legacy, false);
        let issuer = entry("B", RestoreIssuer, true);
        let cleanup = entry("C", RestoreCleanup, true);
        let old_issuer = entry("D", GenerationIssuer, false);
        let generation = entry("E", Generation, true);
        let generation_id = generation.identity_digest().unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_storage_principals VALUES('generation',?,'generation')",
            vec![generation_id.clone().into()],
        ))
        .await
        .unwrap();
        let legacy_id = legacy.identity_digest().unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_storage_principals VALUES('legacy',?,'legacy')",
            vec![legacy_id.into()],
        ))
        .await
        .unwrap();
        for name in [
            "m20261212_000319_storage_principal_purposes",
            "m20261212_000320_storage_principal_history",
            "m20261212_000322_storage_principal_changes",
            "m20261212_000323_storage_principal_change_fence",
        ] {
            crate::migrations::migrations()
                .into_iter()
                .find(|m| m.name() == name)
                .unwrap()
                .up(&SchemaManager::new(&db))
                .await
                .unwrap();
        }
        let backend = SupportedBackend::Sqlite;
        let cleanup_id = cleanup.identity_digest().unwrap();
        let issuer_id = issuer.identity_digest().unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            principal_purpose::bind_restore_pair_on(&tx, backend, &cleanup_id, &issuer_id)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let mut request = AwsStoragePrincipalHistory {
            evidence_id: Uuid::new_v4(),
            attestor_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "a".repeat(64)),
            entries: vec![cleanup, issuer, old_issuer.clone(), generation],
        };
        let tx = db.begin().await.unwrap();
        assert!(
            persist_on(&tx, backend, prepare(&request).unwrap())
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        request.entries.push(legacy);
        let tx = db.begin().await.unwrap();
        persist_on(&tx, backend, prepare(&request).unwrap())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        principal_purpose::bind_restore_pair_on(&tx, backend, &cleanup_id, &issuer_id)
            .await
            .unwrap();
        assert!(
            require_allowed_on(
                &tx,
                backend,
                &old_issuer.identity_digest().unwrap(),
                "generation_issuer"
            )
            .await
            .is_err()
        );
        request.entries.reverse();
        persist_on(&tx, backend, prepare(&request).unwrap())
            .await
            .unwrap();
        request
            .entries
            .iter_mut()
            .find(|e| e.role_id == old_issuer.role_id)
            .unwrap()
            .dispatch_allowed = true;
        assert!(
            persist_on(&tx, backend, prepare(&request).unwrap())
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let tx = db.begin().await.unwrap();
        require_allowed_on(&tx, backend, &generation_id, "generation")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        db.execute_unprepared(
            "INSERT INTO module_artifact_storage_principal_retirements VALUES('generation')",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            require_allowed_on(&tx, backend, &generation_id, "generation")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let mut change = AwsStoragePrincipalChange {
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "b".repeat(64)),
            attestor_id: Uuid::new_v4(),
            account: "123456789012".into(),
            role_id: format!("AROA{}", "F".repeat(16)),
            purpose: GenerationIssuer,
            action: AwsStoragePrincipalChangeAction::Admit,
        };
        let new_id = aws_sts::role_identity_digest(&change.account, &change.role_id);
        // Evidence used for the historical seal cannot authorize a new role.
        let mut reused = change.clone();
        reused.evidence_id = request.evidence_id;
        let tx = db.begin().await.unwrap();
        assert!(persist_change_on(&tx, backend, &reused).await.is_err());
        tx.rollback().await.unwrap();
        let tx = db.begin().await.unwrap();
        persist_change_on(&tx, backend, &change).await.unwrap();
        persist_change_on(&tx, backend, &change).await.unwrap();
        assert!(
            allowed_on(&tx, backend, &new_id, "generation_issuer")
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        let admission = change.clone();
        change.evidence_id = Uuid::new_v4();
        change.action = AwsStoragePrincipalChangeAction::Revoke;
        let tx = db.begin().await.unwrap();
        persist_change_on(&tx, backend, &change).await.unwrap();
        assert!(
            !allowed_on(&tx, backend, &new_id, "generation_issuer")
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        persist_change_on(&tx, backend, &admission).await.unwrap();
        assert!(
            !allowed_on(&tx, backend, &new_id, "generation_issuer")
                .await
                .unwrap()
        );
        let mut replay = admission;
        replay.evidence_id = Uuid::new_v4();
        assert!(persist_change_on(&tx, backend, &replay).await.is_err());
        replay.role_id = old_issuer.role_id.clone();
        assert!(persist_change_on(&tx, backend, &replay).await.is_err());
        tx.rollback().await.unwrap();
        assert!(
            db.execute_unprepared("DELETE FROM module_artifact_storage_principal_changes")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE module_artifact_storage_principal_changes SET action='admit'"
            )
            .await
            .is_err()
        );
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO module_artifact_storage_principal_changes SELECT * FROM module_artifact_storage_principal_changes").await.is_err());
        assert!(
            db.execute_unprepared("DELETE FROM module_artifact_storage_principal_history")
                .await
                .is_err()
        );
    }
}
