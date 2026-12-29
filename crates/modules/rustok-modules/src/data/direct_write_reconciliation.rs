//! Host-only reconciliation of exact direct private-write allocations.
//! No external DELETE is issued. The allocation ledger remains the authority.

use chrono::{DateTime, NaiveDate, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::{
    ArtifactDataError, ArtifactDataNamespace, helpers::*, types::lock_artifact_data_namespace_on,
};
use crate::{
    backend::SupportedBackend,
    migrations::m20261228_000364_direct_write_reconciliation::{
        complete_visibility_sql, direct_key_unreferenced_sql,
    },
};
use rustok_storage::{ObjectKey, ObjectScope, ObjectZone, StorageRuntime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectWriteDisposition {
    NeverDispatched,
    TerminalNoFurtherEffects,
}

impl DirectWriteDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::NeverDispatched => "never_dispatched",
            Self::TerminalNoFurtherEffects => "terminal_no_further_effects",
        }
    }
}

/// Trusted host request. The key must identify an existing permanent
/// allocation, never a storage listing entry or arbitrary provider path.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectWriteReconciliationRequest {
    pub tenant_id: Uuid,
    pub data_owner_id: Uuid,
    pub namespace_instance_id: Uuid,
    pub storage_key: String,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub disposition: DirectWriteDisposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectWriteKind {
    Object,
    UploadChunk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectWriteReservationIdentity {
    pub tenant_id: Uuid,
    pub data_owner_id: Uuid,
    pub namespace_instance_id: Uuid,
    pub storage_key: String,
    pub kind: DirectWriteKind,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectWriteReconciliationReceipt {
    pub request: DirectWriteReconciliationRequest,
    pub recorded_at: DateTime<Utc>,
}

/// No permissive default. The host authenticates the current actor and
/// independent terminal evidence for this exact deployment/storage/key and
/// legal/retention/hold policy. A paused dispatcher, earlier binary or
/// delayed provider retry must be unable to start/cause further effects.
/// A caller's role, age, HEAD result or claimed disposition is not proof.
/// Port callbacks read retained evidence/current authority under owner
/// fences; no provider I/O may be performed while this transaction is held.
#[async_trait::async_trait]
pub trait DirectWriteReconciliationAuthorizer: Send + Sync {
    type LockedAuthority: Send + Sync;

    async fn prepare(&self) -> Result<(), ArtifactDataError>;

    async fn lock_authority_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &DirectWriteReconciliationRequest,
    ) -> Result<Self::LockedAuthority, ArtifactDataError>;

    async fn authorize_on(
        &self,
        transaction: &DatabaseTransaction,
        storage: &StorageRuntime,
        request: &DirectWriteReconciliationRequest,
        identity: &DirectWriteReservationIdentity,
        namespace: &ArtifactDataNamespace,
        authority: &Self::LockedAuthority,
    ) -> Result<(), ArtifactDataError>;

    async fn ensure_authority_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &DirectWriteReconciliationRequest,
        authority: &Self::LockedAuthority,
    ) -> Result<(), ArtifactDataError>;
}

pub struct ArtifactDataDirectWriteReconciliationService<A> {
    db: DatabaseConnection,
    storage: StorageRuntime,
    authorizer: A,
}

impl<A: DirectWriteReconciliationAuthorizer> ArtifactDataDirectWriteReconciliationService<A> {
    pub fn new(db: DatabaseConnection, storage: StorageRuntime, authorizer: A) -> Self {
        Self {
            db,
            storage,
            authorizer,
        }
    }

    /// Independent evidence and a current provider HEAD must both establish
    /// absence. If bytes remain visible, stop: only a separately approved
    /// provider cleanup may remove them. Authorization and namespace/key
    /// identity are rechecked after the external observation. Receipt and
    /// irreversible abandonment are one transaction.
    pub async fn reconcile_absent(
        &self,
        request: DirectWriteReconciliationRequest,
    ) -> Result<DirectWriteReconciliationReceipt, ArtifactDataError> {
        let identity = validate_request(&request)?;
        if let Some(receipt) = self.review(&request, &identity, false).await? {
            return Ok(receipt);
        }
        crate::collection_absence::confirm_absence(
            &self.storage,
            &object_store::path::Path::from(identity.storage_key.as_str()),
        )
        .await
        .map_err(storage_error)?;
        self.review(&request, &identity, true)
            .await?
            .ok_or(ArtifactDataError::PurgePrecondition)
    }

    /// Run both preflight and settlement through the same locked owner path.
    /// On settlement the immutable attestation is inserted before the key
    /// transition; neither can commit without the other.
    async fn review(
        &self,
        request: &DirectWriteReconciliationRequest,
        identity: &DirectWriteReservationIdentity,
        settle: bool,
    ) -> Result<Option<DirectWriteReconciliationReceipt>, ArtifactDataError> {
        self.authorizer.prepare().await?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&tx, request.tenant_id).await?;
        let authority = self.authorizer.lock_authority_on(&tx, request).await?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(storage_error)?;
        let namespace = lock_artifact_data_namespace_on(
            &tx,
            identity.tenant_id,
            identity.data_owner_id,
            identity.namespace_instance_id,
        )
        .await?
        .ok_or(ArtifactDataError::PurgePrecondition)?
        .0;
        if backend == SupportedBackend::Postgres {
            let row = tx
                .query_one_raw(Statement::from_string(
                    backend.db_backend(),
                    complete_visibility_sql(),
                ))
                .await
                .map_err(storage_error)?
                .ok_or(ArtifactDataError::PurgePrecondition)?;
            if !row.try_get::<bool>("", "visible").map_err(storage_error)? {
                return Err(ArtifactDataError::PolicyDenied);
            }
        }
        let values = key_values(identity, backend);
        let guard = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT state, retired_at IS NOT NULL AS retired, abandoned_at IS NOT NULL AS abandoned,
                        abandoned_at FROM module_artifact_data_physical_keys
                 WHERE storage_key={} AND tenant_id={} AND data_owner_id={} AND namespace_instance_id={}{}",
                backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4),
                if backend == SupportedBackend::Postgres { " FOR UPDATE" } else { "" },
            ),
            values.clone(),
        )).await.map_err(storage_error)?.ok_or(ArtifactDataError::PurgePrecondition)?;
        self.authorizer
            .authorize_on(
                &tx,
                &self.storage,
                request,
                identity,
                &namespace,
                &authority,
            )
            .await?;
        let state: String = guard.try_get("", "state").map_err(storage_error)?;
        let retired = backend
            .bool_from_row(&guard, "retired")
            .map_err(storage_error)?;
        let abandoned = backend
            .bool_from_row(&guard, "abandoned")
            .map_err(storage_error)?;
        if state != "reserved" || retired {
            return Err(ArtifactDataError::PurgePrecondition);
        }
        let receipt = load_receipt(&tx, backend, identity).await?;
        if let Some(receipt) = receipt {
            if receipt.request != *request {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            if !abandoned
                || backend
                    .datetime_from_row(&guard, "abandoned_at")
                    .map_err(storage_error)?
                    != receipt.recorded_at
            {
                return Err(ArtifactDataError::PurgePrecondition);
            }
            self.authorizer
                .ensure_authority_on(&tx, request, &authority)
                .await?;
            tx.commit().await.map_err(storage_error)?;
            return Ok(Some(receipt));
        }
        if abandoned {
            return Err(ArtifactDataError::PurgePrecondition);
        }
        let unreferenced = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT 1 AS present FROM module_artifact_data_physical_keys k
                    WHERE k.storage_key={} AND k.tenant_id={} AND k.data_owner_id={} AND k.namespace_instance_id={}
                    AND {}", backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4),direct_key_unreferenced_sql("k")),
            values.clone(),
        )).await.map_err(storage_error)?.is_some();
        if !unreferenced {
            return Err(ArtifactDataError::PurgePrecondition);
        }
        if !settle {
            self.authorizer
                .ensure_authority_on(&tx, request, &authority)
                .await?;
            tx.commit().await.map_err(storage_error)?;
            return Ok(None);
        }

        let mut insert = values.clone();
        insert.extend([
            backend.uuid_value(request.evidence_id),
            request.evidence_digest.clone().into(),
            backend.uuid_value(request.attestor_id),
            request.disposition.as_str().into(),
        ]);
        let placeholders = (1..=8)
            .map(|i| backend.placeholder(i))
            .collect::<Vec<_>>()
            .join(",");
        let inserted = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_artifact_data_direct_write_reconciliations
                (storage_key,tenant_id,data_owner_id,namespace_instance_id,evidence_id,evidence_digest,attestor_id,disposition,recorded_at)
                VALUES ({placeholders},{})",backend.lease_now_sql()),
            insert,
        )).await.map_err(storage_error)?;
        if inserted.rows_affected() != 1 {
            return Err(ArtifactDataError::PurgePrecondition);
        }
        let updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE module_artifact_data_physical_keys
                SET abandoned_at=(SELECT recorded_at FROM module_artifact_data_direct_write_reconciliations WHERE storage_key={key})
                WHERE storage_key={key} AND tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND state='reserved' AND retired_at IS NULL AND abandoned_at IS NULL",
                backend.placeholder(2),backend.placeholder(3),backend.placeholder(4),key=backend.placeholder(1)),
            values,
        )).await.map_err(storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(ArtifactDataError::PurgePrecondition);
        }
        let receipt = load_receipt(&tx, backend, identity)
            .await?
            .ok_or(ArtifactDataError::PurgePrecondition)?;
        self.authorizer
            .ensure_authority_on(&tx, request, &authority)
            .await?;
        tx.commit().await.map_err(storage_error)?;
        Ok(Some(receipt))
    }
}

fn key_values(
    identity: &DirectWriteReservationIdentity,
    backend: SupportedBackend,
) -> Vec<sea_orm::Value> {
    vec![
        identity.storage_key.clone().into(),
        backend.uuid_value(identity.tenant_id),
        backend.uuid_value(identity.data_owner_id),
        backend.uuid_value(identity.namespace_instance_id),
    ]
}

async fn load_receipt(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    identity: &DirectWriteReservationIdentity,
) -> Result<Option<DirectWriteReconciliationReceipt>, ArtifactDataError> {
    let row=tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT evidence_id,evidence_digest,attestor_id,disposition,recorded_at
                FROM module_artifact_data_direct_write_reconciliations
                WHERE storage_key={} AND tenant_id={} AND data_owner_id={} AND namespace_instance_id={}",
            backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4)),
        key_values(identity,backend),
    )).await.map_err(storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let disposition = match row
        .try_get::<String>("", "disposition")
        .map_err(storage_error)?
        .as_str()
    {
        "never_dispatched" => DirectWriteDisposition::NeverDispatched,
        "terminal_no_further_effects" => DirectWriteDisposition::TerminalNoFurtherEffects,
        _ => return Err(ArtifactDataError::PurgePrecondition),
    };
    Ok(Some(DirectWriteReconciliationReceipt {
        request: DirectWriteReconciliationRequest {
            tenant_id: identity.tenant_id,
            data_owner_id: identity.data_owner_id,
            namespace_instance_id: identity.namespace_instance_id,
            storage_key: identity.storage_key.clone(),
            evidence_id: uuid_from_row(&row, "evidence_id", backend)?,
            evidence_digest: row.try_get("", "evidence_digest").map_err(storage_error)?,
            attestor_id: uuid_from_row(&row, "attestor_id", backend)?,
            disposition,
        },
        recorded_at: backend
            .datetime_from_row(&row, "recorded_at")
            .map_err(storage_error)?,
    }))
}

fn validate_request(
    request: &DirectWriteReconciliationRequest,
) -> Result<DirectWriteReservationIdentity, ArtifactDataError> {
    let invalid = || ArtifactDataError::InvalidObject;
    if request.tenant_id.is_nil()
        || request.data_owner_id.is_nil()
        || request.namespace_instance_id.is_nil()
        || request.evidence_id.is_nil()
        || request.attestor_id.is_nil()
        || !crate::installation::valid_digest(&request.evidence_digest)
        || request.storage_key.len() > 512
    {
        return Err(invalid());
    }
    // Rebuild the path through the canonical storage owner, rather than
    // accepting suffix, prefix, slashes or percent encoding as authority.
    let parts: Vec<&str> = request.storage_key.split('/').collect();
    if parts.len() != 13 {
        return Err(invalid());
    }
    let (file, extension) = parts[12].split_once('.').ok_or_else(invalid)?;
    let (zone, kind) = match (parts[1], extension) {
        ("objects", "object") => (ObjectZone::Objects, DirectWriteKind::Object),
        ("staging", "part") => (ObjectZone::Staging, DirectWriteKind::UploadChunk),
        _ => return Err(invalid()),
    };
    let date = NaiveDate::from_ymd_opt(
        parts[8].parse().map_err(|_| invalid())?,
        parts[9].parse().map_err(|_| invalid())?,
        parts[10].parse().map_err(|_| invalid())?,
    )
    .and_then(|date| date.and_hms_opt(0, 0, 0))
    .ok_or_else(invalid)?
    .and_utc();
    let object_id = Uuid::parse_str(file).map_err(|_| invalid())?;
    let key = ObjectKey::chronological(
        "module-artifact-data",
        zone,
        ObjectScope::Namespace {
            tenant_id: request.tenant_id,
            owner_id: request.data_owner_id,
            instance_id: request.namespace_instance_id,
        },
        date,
        object_id,
        extension,
    )
    .map_err(|_| invalid())?
    .to_string();
    if key != request.storage_key {
        return Err(invalid());
    }
    Ok(DirectWriteReservationIdentity {
        tenant_id: request.tenant_id,
        data_owner_id: request.data_owner_id,
        namespace_instance_id: request.namespace_instance_id,
        storage_key: key,
        kind,
    })
}
