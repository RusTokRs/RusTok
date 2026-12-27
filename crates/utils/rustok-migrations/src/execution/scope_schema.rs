//! Exact, bounded reference schema definition observation for isolated
//! recovery. The signed execution permit must bind this independent evidence.

use super::{
    ExecutionError, RestoredDatabaseIdentity, Result, connect_locked_database, recovery,
    restored_inventory_sha256,
};
use sea_orm_migration::sea_orm::{AccessMode, IsolationLevel, TransactionTrait};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeSchemaEvidence {
    pub reference_database: String,
    pub reference_database_identity: RestoredDatabaseIdentity,
    pub target_inventory_sha256: String,
    pub schema_definition_sha256: String,
}

impl StandardScopeSchemaEvidence {
    pub fn validate(&self) -> Result<()> {
        self.reference_database_identity.validate()?;
        if !recovery::valid_isolated_database(&self.reference_database)
            || !super::scope_completion::valid_digest(&self.target_inventory_sha256)
            || !super::scope_completion::valid_digest(&self.schema_definition_sha256)
        {
            return Err(ExecutionError::InvalidRestoredHistory(
                "invalid independent schema definition evidence",
            ));
        }
        Ok(())
    }

    pub fn read(reader: impl Read) -> Result<Self> {
        const MAX_BYTES: u64 = 64 * 1024;
        let mut bytes = Vec::new();
        reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ExecutionError::InvalidRestoredHistory(
                "schema definition evidence exceeds size bound",
            ));
        }
        let evidence: Self = serde_json::from_slice(&bytes)?;
        evidence.validate()?;
        Ok(evidence)
    }

    pub fn digest(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "sha256:{}",
            rustok_api::manifest_hash::hash_manifest(self)?
        ))
    }
}

/// Read only a separately constructed private reference database. The
/// compiled inventory digest binds the intended target, not proof that every
/// owner or migration was independently admitted or executed in the reference.
pub async fn observe_standard_scope_schema_reference(
    url: &str,
    inventory: &crate::MigrationInventory,
    pg_dump: &Path,
) -> Result<StandardScopeSchemaEvidence> {
    let target_inventory_sha256 = restored_inventory_sha256(inventory)?;
    let database = connect_locked_database(url).await?;
    let result: Result<StandardScopeSchemaEvidence> = async {
        let tx = database
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let observed: Result<StandardScopeSchemaEvidence> = async {
            let (reference_database, reference_database_identity) =
                recovery::observe_isolated_database(&tx).await?;
            let schema_definition_sha256 =
                super::super::verification::restore_schema_definition_sha256(&tx, url, pg_dump)
                    .await
                    .map_err(|_| {
                        ExecutionError::InvalidRestoredHistory(
                            "reference schema definition observation failed",
                        )
                    })?;
            let evidence = StandardScopeSchemaEvidence {
                reference_database,
                reference_database_identity,
                target_inventory_sha256,
                schema_definition_sha256,
            };
            evidence.validate()?;
            Ok(evidence)
        }
        .await;
        match observed {
            Ok(evidence) => {
                tx.commit().await?;
                Ok(evidence)
            }
            Err(error) => match tx.rollback().await {
                Ok(()) => Err(error),
                Err(cleanup) => Err(ExecutionError::Cleanup {
                    execution: Box::new(error),
                    cleanup,
                }),
            },
        }
    }
    .await;
    match (result, database.close().await) {
        (Ok(evidence), Ok(())) => Ok(evidence),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(cleanup)) => Err(cleanup.into()),
        (Err(error), Err(cleanup)) => Err(ExecutionError::Cleanup {
            execution: Box::new(error),
            cleanup,
        }),
    }
}
