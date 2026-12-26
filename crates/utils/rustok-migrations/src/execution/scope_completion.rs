//! Durable isolated execution evidence. It records a terminal observation
//! under the migration writer lock; it never grants serving authority.

use super::scope_authorization::{
    StandardScopeExecutionAuthorization, VerifiedStandardScopeAuthorization,
};
use super::{
    CapturedMigration, ExecutionError, RestoredDatabaseIdentity, RestoredPhasePreview,
    RestoredStandardScopeReview, Result, Step, connect_locked_database, recovery,
    review_standard_scope_request,
};
use sea_orm_migration::{
    prelude::MigrationName,
    sea_orm::{AccessMode, IsolationLevel, TransactionTrait},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

const COMPLETION_CONTRACT: &str = "rustok.backup.standard_scope_completion.v1";
const MAX_RECEIPT_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredJournalRow {
    pub version: String,
    pub applied_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeCompletionPayload {
    pub contract: String,
    pub operation_id: Uuid,
    pub actor_id: Uuid,
    pub reviewed_request_sha256: String,
    pub signed_authorization_sha256: String,
    pub archive_sha256: String,
    pub target_inventory_sha256: String,
    pub target_release_receipt_digest: String,
    pub database: String,
    pub database_identity: RestoredDatabaseIdentity,
    pub captured_journal_sha256: String,
    pub retained_source_binding: Option<CapturedMigration>,
    pub deferred_target_binding: Option<String>,
    pub excluded_modules: Vec<String>,
    pub completed_data_steps: Vec<String>,
    pub terminal_journal: Vec<RestoredJournalRow>,
    pub terminal_journal_sha256: String,
    pub active_schema_verified: bool,
    pub storage_verified: bool,
    pub serving_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardScopeCompletionReceipt {
    pub payload: StandardScopeCompletionPayload,
    pub receipt_sha256: String,
}

pub(super) struct CompletionContext {
    pub reviewed_request_sha256: String,
    pub archive_sha256: String,
    pub target_inventory_sha256: String,
    pub review: RestoredStandardScopeReview,
    pub excluded_modules: Vec<String>,
}

fn invalid(reason: &'static str) -> ExecutionError {
    ExecutionError::InvalidRestoredHistory(reason)
}

pub(super) fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn journal_digest(rows: &[RestoredJournalRow]) -> Result<String> {
    // Same ordered row serialization as the archived MigrationJournal.
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(rows)?)))
}

impl StandardScopeCompletionReceipt {
    pub(super) fn from_observation(
        authority: &VerifiedStandardScopeAuthorization,
        context: &CompletionContext,
        database: &str,
        database_identity: &RestoredDatabaseIdentity,
        captured: &[CapturedMigration],
        pending: &[Step],
        terminal: Vec<(String, i64)>,
    ) -> Result<Self> {
        let initial = captured
            .iter()
            .map(|row| RestoredJournalRow {
                version: row.version.clone(),
                applied_at: row.applied_at,
            })
            .collect::<Vec<_>>();
        let terminal_journal = terminal
            .into_iter()
            .map(|(version, applied_at)| RestoredJournalRow {
                version,
                applied_at,
            })
            .collect::<Vec<_>>();
        let payload = StandardScopeCompletionPayload {
            contract: COMPLETION_CONTRACT.to_owned(),
            operation_id: authority.operation_id,
            actor_id: authority.actor_id,
            reviewed_request_sha256: context.reviewed_request_sha256.clone(),
            signed_authorization_sha256: authority.signed_authorization_sha256.clone(),
            archive_sha256: context.archive_sha256.clone(),
            target_inventory_sha256: context.target_inventory_sha256.clone(),
            target_release_receipt_digest: authority.target_release_receipt_digest.clone(),
            database: database.to_owned(),
            database_identity: database_identity.clone(),
            captured_journal_sha256: journal_digest(&initial)?,
            retained_source_binding: context
                .review
                .migration_plan
                .retained_source_binding
                .clone(),
            deferred_target_binding: context
                .review
                .migration_plan
                .deferred_target_binding
                .clone(),
            excluded_modules: context.excluded_modules.clone(),
            completed_data_steps: pending.iter().map(|step| step.name().to_owned()).collect(),
            terminal_journal_sha256: journal_digest(&terminal_journal)?,
            terminal_journal,
            active_schema_verified: false,
            storage_verified: false,
            serving_authorized: false,
        };
        let receipt_sha256 = rustok_api::manifest_hash::hash_manifest(&payload)?;
        Ok(Self {
            payload,
            receipt_sha256,
        })
    }

    /// Detect malformed or changed receipt bytes. Even an intact digest is
    /// not an authenticated or current observation; admission must check
    /// the signed permit, live target, active owner/schema and effects.
    pub fn validate_integrity(&self) -> Result<()> {
        let payload = &self.payload;
        payload.database_identity.validate()?;
        let steps: BTreeSet<&str> = payload
            .completed_data_steps
            .iter()
            .map(String::as_str)
            .collect();
        let initial = payload
            .terminal_journal
            .iter()
            .filter(|row| !steps.contains(row.version.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if steps.len() != payload.completed_data_steps.len()
            || steps
                .iter()
                .any(|name| name.is_empty() || super::installation_binding(name))
            || initial.len().saturating_add(steps.len()) != payload.terminal_journal.len()
            || journal_digest(&initial)? != payload.captured_journal_sha256
            || payload
                .retained_source_binding
                .as_ref()
                .is_some_and(|marker| {
                    marker.owner != crate::MigrationOwner::Platform
                        || !super::installation_binding(&marker.version)
                        || !initial.iter().any(|row| {
                            row.version == marker.version && row.applied_at == marker.applied_at
                        })
                })
            || payload
                .deferred_target_binding
                .as_ref()
                .is_some_and(|marker| {
                    !super::installation_binding(marker)
                        || payload
                            .terminal_journal
                            .iter()
                            .any(|row| &row.version == marker)
                })
        {
            return Err(invalid(
                "isolated scope completion journal boundary is invalid",
            ));
        }
        if payload.contract != COMPLETION_CONTRACT
            || ![
                &payload.reviewed_request_sha256,
                &payload.signed_authorization_sha256,
                &payload.archive_sha256,
                &payload.target_inventory_sha256,
                &payload.captured_journal_sha256,
                &payload.terminal_journal_sha256,
            ]
            .iter()
            .all(|digest| valid_digest(digest))
            || !payload
                .target_release_receipt_digest
                .strip_prefix("sha256:")
                .is_some_and(valid_digest)
            || !super::recovery::valid_isolated_database(&payload.database)
            || payload.operation_id.is_nil()
            || payload.actor_id.is_nil()
            || payload.terminal_journal.is_empty()
            || payload.terminal_journal.len() > 4096
            || payload
                .terminal_journal
                .windows(2)
                .any(|rows| rows[0].version >= rows[1].version)
            || payload
                .terminal_journal
                .iter()
                .any(|row| row.version.is_empty() || row.applied_at < 0)
            || payload.active_schema_verified
            || payload.storage_verified
            || payload.serving_authorized
            || payload.terminal_journal_sha256 != journal_digest(&payload.terminal_journal)?
            || self.receipt_sha256 != rustok_api::manifest_hash::hash_manifest(payload)?
        {
            return Err(invalid("isolated scope completion evidence is invalid"));
        }
        Ok(())
    }

    pub fn read(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        reader.take(MAX_RECEIPT_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECEIPT_BYTES {
            return Err(invalid("scope completion evidence is too large"));
        }
        let receipt: Self = serde_json::from_slice(&bytes)?;
        receipt.validate_integrity()?;
        Ok(receipt)
    }

    /// Publish verified bytes from a private temporary file without replacing
    /// any existing destination. The caller provisions a private parent.
    pub fn write_new(&self, destination: &Path) -> Result<()> {
        self.validate_integrity()?;
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.write_all(b"\n")?;
        if file.as_file().metadata()?.len() > MAX_RECEIPT_BYTES {
            return Err(invalid("scope completion evidence is too large"));
        }
        file.as_file().sync_all()?;
        file.persist_noclobber(destination)
            .map_err(|error| error.error)?;
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    }
}

/// Independently compare completion evidence with the actual isolated target.
/// Verify the historical signature and exact reviewed inventory before any
/// connection. Acquire the canonical migration writer fence before the
/// read-only snapshot. Never build a runnable migration session or apply DDL.
/// This observation is neither proof of when the steps ran nor admission.
pub async fn verify_standard_scope_completion(
    url: &str,
    inventory: crate::MigrationInventory,
    preview: &RestoredPhasePreview,
    acknowledgement: &str,
    authorization: &StandardScopeExecutionAuthorization,
    trusted_key_base64: &str,
    receipt: &StandardScopeCompletionReceipt,
) -> Result<()> {
    verify_scope_completion_inner(
        url,
        inventory,
        preview,
        acknowledgement,
        authorization,
        trusted_key_base64,
        receipt,
        None,
    )
    .await
}

/// Match the actual terminal journal and schema definitions in the same
/// locked read-only snapshot. The reference evidence must match the exact
/// schema evidence digest attested by the historical signed permit.
pub async fn verify_standard_scope_schema(
    url: &str,
    inventory: crate::MigrationInventory,
    preview: &RestoredPhasePreview,
    acknowledgement: &str,
    authorization: &StandardScopeExecutionAuthorization,
    trusted_key_base64: &str,
    receipt: &StandardScopeCompletionReceipt,
    evidence: &super::scope_schema::StandardScopeSchemaEvidence,
    pg_dump: &Path,
) -> Result<()> {
    verify_scope_completion_inner(
        url,
        inventory,
        preview,
        acknowledgement,
        authorization,
        trusted_key_base64,
        receipt,
        Some((evidence, pg_dump)),
    )
    .await
}

async fn verify_scope_completion_inner(
    url: &str,
    inventory: crate::MigrationInventory,
    preview: &RestoredPhasePreview,
    acknowledgement: &str,
    authorization: &StandardScopeExecutionAuthorization,
    trusted_key_base64: &str,
    receipt: &StandardScopeCompletionReceipt,
    schema: Option<(&super::scope_schema::StandardScopeSchemaEvidence, &Path)>,
) -> Result<()> {
    receipt.validate_integrity()?;
    let review = review_standard_scope_request(&inventory, preview, acknowledgement)?;
    let authority = authorization.verify_historical_signature(preview, trusted_key_base64)?;
    let phase = &preview.request.phase;
    if let Some((evidence, _)) = schema {
        if evidence.digest()? != authorization.payload.target_schema_evidence_digest
            || evidence.target_inventory_sha256 != preview.request.target_inventory_sha256
            || evidence.reference_database_identity == phase.database_identity
        {
            return Err(invalid(
                "schema reference differs from signed independent evidence",
            ));
        }
    }
    let selected: BTreeSet<_> = review
        .migration_plan
        .pending
        .iter()
        .map(String::as_str)
        .collect();
    let pending = inventory
        .into_migrations()
        .into_iter()
        .filter(|migration| selected.contains(migration.name()))
        .map(Step::from)
        .collect::<Vec<_>>();
    let context = CompletionContext {
        reviewed_request_sha256: preview.acknowledgement_sha256.clone(),
        archive_sha256: preview.request.archive_sha256.clone(),
        target_inventory_sha256: preview.request.target_inventory_sha256.clone(),
        review,
        excluded_modules: phase.excluded_modules.clone(),
    };
    let reported = receipt
        .payload
        .terminal_journal
        .iter()
        .map(|row| (row.version.clone(), row.applied_at))
        .collect::<Vec<_>>();
    if recovery::validate_observed_progress(&reported, &phase.captured, &pending)? != pending.len()
        || StandardScopeCompletionReceipt::from_observation(
            &authority,
            &context,
            &phase.isolated_database,
            &phase.database_identity,
            &phase.captured,
            &pending,
            reported.clone(),
        )? != *receipt
    {
        return Err(invalid(
            "scope completion differs from signed reviewed request",
        ));
    }

    let database = connect_locked_database(url).await?;
    let result: Result<()> = async {
        let tx = database
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let observed: Result<()> = async {
            recovery::check_database(&tx, &phase.isolated_database, &phase.database_identity)
                .await?;
            let terminal = rustok_core::migrations::observe_postgres_migration_journal(&tx).await?;
            if terminal != reported {
                return Err(invalid(
                    "live isolated journal differs from scope completion",
                ));
            }
            if let Some((evidence, pg_dump)) = schema {
                let actual =
                    crate::verification::restore_schema_definition_sha256(&tx, url, pg_dump)
                        .await
                        .map_err(|_| invalid("live schema definition observation failed"))?;
                if actual != evidence.schema_definition_sha256 {
                    return Err(invalid(
                        "live schema definitions differ from signed reference",
                    ));
                }
            }
            Ok(())
        }
        .await;
        match observed {
            Ok(()) => {
                tx.commit().await?;
                Ok(())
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
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(cleanup)) => Err(cleanup.into()),
        (Err(error), Err(cleanup)) => Err(ExecutionError::Cleanup {
            execution: Box::new(error),
            cleanup,
        }),
    }
}
