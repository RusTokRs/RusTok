//! Coverage review for explicitly nominated owner/tenant observations.
//! Input files are diagnostics, not signed live execution or serving authority.

use super::{
    ExecutionError, LocalStorageVerification, RestoredOwnerReferenceObservation, Result,
    StandardScopeCompletionReceipt,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io::Read};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredOwnerScope {
    pub owner: String,
    pub tenant_id: Uuid,
}

/// All entries are operator-supplied; the required roster must be determined
/// by a separately admitted composition and current tenant/owner authority.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredOwnerCoverageBundle {
    pub reviewed_request_sha256: String,
    pub root_device: u64,
    pub root_inode: u64,
    pub required: Vec<RestoredOwnerScope>,
    pub storage: LocalStorageVerification,
    pub observations: Vec<RestoredOwnerReferenceObservation>,
}

#[derive(Debug, Serialize)]
pub struct RestoredOwnerCoverageReview {
    pub reviewed_request_sha256: String,
    pub archive_sha256: String,
    pub terminal_journal_sha256: String,
    pub database: String,
    pub database_identity: super::RestoredDatabaseIdentity,
    pub storage_root_device: u64,
    pub storage_root_inode: u64,
    pub covered_scopes: usize,
    pub reported_scope_matches: bool,
    pub all_owners_verified: bool,
    pub serving_authorized: bool,
}

impl RestoredOwnerCoverageBundle {
    pub fn read(reader: impl Read) -> Result<Self> {
        const MAX_BYTES: u64 = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("owner coverage evidence exceeds size bound"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

fn invalid(message: &'static str) -> ExecutionError {
    ExecutionError::InvalidRestoredHistory(message)
}

fn valid_scope(scope: &RestoredOwnerScope) -> bool {
    !scope.tenant_id.is_nil()
        && !scope.owner.is_empty()
        && scope.owner.len() <= 128
        && scope
            .owner
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Refuse missing, duplicate, unexpected, failed and foreign observations.
/// A matching *reported* roster is not all-owner coverage, live evidence
/// authentication, placement authorization or permission to serve.
pub fn review_owner_reference_coverage(
    completion: &StandardScopeCompletionReceipt,
    bundle: &RestoredOwnerCoverageBundle,
) -> Result<RestoredOwnerCoverageReview> {
    completion.validate_integrity()?;
    let payload = &completion.payload;
    let storage = &bundle.storage;
    if bundle.reviewed_request_sha256 != payload.reviewed_request_sha256
        || storage.archive_sha256 != payload.archive_sha256
        || storage.root_device != bundle.root_device
        || storage.root_inode != bundle.root_inode
        || bundle.root_inode == 0
        || !storage.archive_objects_match
        || storage.object_count > 100_000
        || storage.owner_references_verified
        || storage.serving_authorized
    {
        return Err(invalid(
            "Storage observation differs from reviewed recovery target",
        ));
    }
    const MAX_SCOPES: usize = 100_000;
    if bundle.required.is_empty()
        || bundle.required.len() > MAX_SCOPES
        || bundle.observations.len() > MAX_SCOPES
    {
        return Err(invalid("owner coverage roster is empty or exceeds bound"));
    }
    let required: BTreeSet<_> = bundle.required.iter().cloned().collect();
    if required.len() != bundle.required.len() || !required.iter().all(valid_scope) {
        return Err(invalid("invalid or duplicate required owner/tenant scope"));
    }
    let mut covered = BTreeSet::new();
    for observation in &bundle.observations {
        let scope = RestoredOwnerScope {
            owner: observation.owner.clone(),
            tenant_id: observation.tenant_id,
        };
        if !required.contains(&scope) || !covered.insert(scope) {
            return Err(invalid("unexpected or duplicate owner/tenant observation"));
        }
        if !observation.verified
            || observation.database.database != payload.database
            || observation.database.database_identity != payload.database_identity
            || observation.database.terminal_journal_sha256 != payload.terminal_journal_sha256
            || observation.root_device != bundle.root_device
            || observation.root_inode != bundle.root_inode
        {
            return Err(invalid(
                "owner reference observation differs from exact restored target or failed",
            ));
        }
    }
    if covered != required {
        return Err(invalid("required owner/tenant observation is missing"));
    }
    Ok(RestoredOwnerCoverageReview {
        reviewed_request_sha256: payload.reviewed_request_sha256.clone(),
        archive_sha256: payload.archive_sha256.clone(),
        terminal_journal_sha256: payload.terminal_journal_sha256.clone(),
        database: payload.database.clone(),
        database_identity: payload.database_identity.clone(),
        storage_root_device: bundle.root_device,
        storage_root_inode: bundle.root_inode,
        covered_scopes: covered.len(),
        reported_scope_matches: true,
        all_owners_verified: false,
        serving_authorized: false,
    })
}
