//! Drain-bound principal registry; no provider credentials are issued here.
use super::{
    ArtifactStorageCutoverService, conflict, load_credential_fence_plan,
    lock_credential_fence_drain, store_error,
};
use crate::{ModuleInstallationError, backend::SupportedBackend};
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoragePrincipalPurpose {
    Legacy,
    Generation,
}

impl StoragePrincipalPurpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Generation => "generation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePrincipalRegistration {
    pub principal_id: Uuid,
    pub drain_id: Uuid,
    pub plan_id: Uuid,
    /// Commitment to the canonical provider/issuer/immutable subject tuple.
    /// Excludes role name, mutable policy, target and purpose from identity.
    pub identity_digest: String,
    pub purpose: StoragePrincipalPurpose,
    pub registrar_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePrincipalRegistrationReceipt {
    pub registration: StoragePrincipalRegistration,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePrincipalRetirement {
    pub principal_id: Uuid,
    pub drain_id: Uuid,
    pub plan_id: Uuid,
    pub operation_id: Uuid,
    pub actor_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePrincipalRetirementReceipt {
    pub retirement: StoragePrincipalRetirement,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePrincipalRecord {
    pub registration: StoragePrincipalRegistrationReceipt,
    /// Local irreversible retirement, not proof of provider revocation.
    pub retirement: Option<StoragePrincipalRetirementReceipt>,
}

async fn ensure_visibility(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<(), ModuleInstallationError> {
    if backend == SupportedBackend::Postgres {
        let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
            "SELECT row_security_active('module_artifact_storage_principals'::regclass)
                 OR row_security_active('module_artifact_storage_principal_retirements'::regclass) AS incomplete",
        )).await.map_err(store_error)?.ok_or_else(|| store_error("principal visibility check returned no row"))?;
        if row.try_get::<bool>("", "incomplete").map_err(store_error)? {
            return Err(store_error(
                "storage principal registry requires complete visibility",
            ));
        }
    }
    Ok(())
}

async fn load(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    principal_id: Uuid,
) -> Result<Option<StoragePrincipalRecord>, ModuleInstallationError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT p.drain_id,p.plan_id,p.identity_digest,p.purpose,p.registrar_id,p.recorded_at,
                        r.operation_id,r.actor_id,r.recorded_at AS retired_at
                 FROM module_artifact_storage_principals p
                 LEFT JOIN module_artifact_storage_principal_retirements r ON r.principal_id=p.principal_id
                    AND r.drain_id=p.drain_id AND r.plan_id=p.plan_id
                 WHERE p.principal_id={}", backend.placeholder(1)),
        vec![backend.uuid_value(principal_id)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let drain_id = backend
            .uuid_from_row(&row, "drain_id")
            .map_err(store_error)?;
        let plan_id = backend
            .uuid_from_row(&row, "plan_id")
            .map_err(store_error)?;
        let purpose: String = row.try_get("", "purpose").map_err(store_error)?;
        let purpose = match purpose.as_str() {
            "legacy" => StoragePrincipalPurpose::Legacy,
            "generation" => StoragePrincipalPurpose::Generation,
            _ => return Err(store_error("invalid storage principal purpose")),
        };
        let recorded_at = backend
            .datetime_from_row(&row, "recorded_at")
            .map_err(store_error)?;
        let retirement = match (
            backend
                .optional_uuid_from_row(&row, "operation_id")
                .map_err(store_error)?,
            backend
                .optional_uuid_from_row(&row, "actor_id")
                .map_err(store_error)?,
            backend
                .optional_datetime_from_row(&row, "retired_at")
                .map_err(store_error)?,
        ) {
            (None, None, None) => None,
            (Some(operation_id), Some(actor_id), Some(at)) if at >= recorded_at => {
                Some(StoragePrincipalRetirementReceipt {
                    retirement: StoragePrincipalRetirement {
                        principal_id,
                        drain_id,
                        plan_id,
                        operation_id,
                        actor_id,
                    },
                    recorded_at: at,
                })
            }
            _ => return Err(store_error("inconsistent storage principal retirement")),
        };
        Ok(StoragePrincipalRecord {
            registration: StoragePrincipalRegistrationReceipt {
                registration: StoragePrincipalRegistration {
                    principal_id,
                    drain_id,
                    plan_id,
                    purpose,
                    identity_digest: row.try_get("", "identity_digest").map_err(store_error)?,
                    registrar_id: backend
                        .uuid_from_row(&row, "registrar_id")
                        .map_err(store_error)?,
                },
                recorded_at,
            },
            retirement,
        })
    })
    .transpose()
}

impl ArtifactStorageCutoverService {
    /// Trusted offline owner only. A registration is not an admission or a credential.
    pub async fn register_storage_principal(
        &self,
        command: StoragePrincipalRegistration,
    ) -> Result<StoragePrincipalRegistrationReceipt, ModuleInstallationError> {
        if [
            command.principal_id,
            command.drain_id,
            command.plan_id,
            command.registrar_id,
        ]
        .iter()
        .any(Uuid::is_nil)
            || !crate::installation::valid_digest(&command.identity_digest)
        {
            return Err(conflict("invalid storage principal registration"));
        }
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, command.drain_id).await?;
        let plan = load_credential_fence_plan(&tx, backend, command.drain_id)
            .await?
            .ok_or_else(|| conflict("storage principal requires declared manifest"))?;
        if plan.plan.plan_id != command.plan_id {
            return Err(conflict("storage principal plan mismatch"));
        }
        let receipt = if let Some(record) = load(&tx, backend, command.principal_id).await? {
            if record.registration.registration != command {
                return Err(conflict(
                    "storage principal registration conflicts with permanent identity",
                ));
            }
            record.registration
        } else {
            let p = backend.placeholder_prefix();
            let result = tx
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_storage_principals
                    (principal_id,drain_id,plan_id,identity_digest,purpose,registrar_id,recorded_at)
                    VALUES ({p}1,{p}2,{p}3,{p}4,{p}5,{p}6,{p}7)"
                    ),
                    vec![
                        backend.uuid_value(command.principal_id),
                        backend.uuid_value(command.drain_id),
                        backend.uuid_value(command.plan_id),
                        command.identity_digest.clone().into(),
                        command.purpose.as_str().into(),
                        backend.uuid_value(command.registrar_id),
                        backend.datetime_value(self.infrastructure.now()),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if result.rows_affected() != 1 {
                return Err(store_error("storage principal registration not recorded"));
            }
            load(&tx, backend, command.principal_id)
                .await?
                .ok_or_else(|| store_error("storage principal registration disappeared"))?
                .registration
        };
        tx.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Retire the exact registered identity permanently; no provider revocation.
    pub async fn retire_storage_principal(
        &self,
        command: StoragePrincipalRetirement,
    ) -> Result<StoragePrincipalRetirementReceipt, ModuleInstallationError> {
        if [
            command.principal_id,
            command.drain_id,
            command.plan_id,
            command.operation_id,
            command.actor_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        {
            return Err(conflict("invalid storage principal retirement"));
        }
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, command.drain_id).await?;
        let record = load(&tx, backend, command.principal_id)
            .await?
            .ok_or_else(|| conflict("storage principal is not registered"))?;
        let registration = &record.registration.registration;
        if registration.drain_id != command.drain_id || registration.plan_id != command.plan_id {
            return Err(conflict("storage principal retirement binding mismatch"));
        }
        let receipt = if let Some(existing) = record.retirement {
            if existing.retirement != command {
                return Err(conflict(
                    "storage principal retirement conflicts with permanent receipt",
                ));
            }
            existing
        } else {
            let p = backend.placeholder_prefix();
            let result = tx
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_storage_principal_retirements
                    (principal_id,drain_id,plan_id,operation_id,actor_id,recorded_at)
                    VALUES ({p}1,{p}2,{p}3,{p}4,{p}5,{p}6)"
                    ),
                    vec![
                        backend.uuid_value(command.principal_id),
                        backend.uuid_value(command.drain_id),
                        backend.uuid_value(command.plan_id),
                        backend.uuid_value(command.operation_id),
                        backend.uuid_value(command.actor_id),
                        backend.datetime_value(self.infrastructure.now()),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if result.rows_affected() != 1 {
                return Err(store_error("storage principal retirement not recorded"));
            }
            load(&tx, backend, command.principal_id)
                .await?
                .and_then(|record| record.retirement)
                .ok_or_else(|| store_error("storage principal retirement disappeared"))?
        };
        tx.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Current record including retirement, from one SQL snapshot.
    pub async fn storage_principal(
        &self,
        principal_id: Uuid,
    ) -> Result<Option<StoragePrincipalRecord>, ModuleInstallationError> {
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        let record = load(&tx, backend, principal_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(record)
    }
}
