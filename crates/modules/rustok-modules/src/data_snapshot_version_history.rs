//! Global, permanent cutover from offline S3 version journals.
use crate::{ArtifactDataError, ArtifactDataRestoreVersionAttempt, backend::SupportedBackend};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

const MAX_EXPORT: usize = 4 * 1024 * 1024;
const MAX_TOTAL: usize = 16 * 1024 * 1024;
const MAX_JOURNALS: usize = 64;
const MAX_RECORDS: usize = 8192;
const MAX_TOTAL_RECORDS: usize = 32768;
const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// Independently authenticated journal source and exact export bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreVersionJournalExport {
    pub source_id: Uuid,
    pub raw_export: String,
}

/// Complete inventory across all tenants/deployments sharing the owner DB.
/// It grants no credentials and never settles a historical effect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreVersionHistoryImport {
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub journals: Vec<ArtifactDataRestoreVersionJournalExport>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    schema: String,
    seal_digest: String,
    seal_size: u64,
    records: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    identity_sha256: String,
    record: RecordKind,
    record_digest: String,
    size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RecordKind {
    Intent,
    Receipt,
}

pub(crate) struct Prepared {
    manifest: String,
    identities: String,
}

fn invalid() -> ArtifactDataError {
    ArtifactDataError::RestorePrecondition
}

fn storage(error: impl std::fmt::Display) -> ArtifactDataError {
    ArtifactDataError::Storage(error.to_string())
}

pub(crate) fn prepare(
    request: &ArtifactDataRestoreVersionHistoryImport,
) -> Result<Prepared, ArtifactDataError> {
    if request.evidence_id.is_nil()
        || request.attestor_id.is_nil()
        || !crate::installation::valid_digest(&request.evidence_digest)
        || request.journals.len() > MAX_JOURNALS
    {
        return Err(invalid());
    }
    let mut sources = BTreeSet::new();
    let mut identities = BTreeSet::new();
    let mut total_bytes = 0usize;
    let mut total_records = 0usize;
    for journal in &request.journals {
        if journal.source_id.is_nil()
            || !sources.insert(journal.source_id)
            || journal.raw_export.is_empty()
            || journal.raw_export.len() > MAX_EXPORT
        {
            return Err(invalid());
        }
        total_bytes = total_bytes
            .checked_add(journal.raw_export.len())
            .ok_or_else(invalid)?;
        if total_bytes > MAX_TOTAL {
            return Err(invalid());
        }
        // Typed parsing rejects duplicate and unknown fields.
        let export: Export = serde_json::from_str(&journal.raw_export).map_err(|_| invalid())?;
        if export.schema != "rustok-aws-s3-version-journal-export-v1"
            || !crate::installation::valid_digest(&export.seal_digest)
            || export.seal_size > MAX_RECORD_BYTES
            || export.records.len() > MAX_RECORDS
        {
            return Err(invalid());
        }
        total_records = total_records
            .checked_add(export.records.len())
            .ok_or_else(invalid)?;
        if total_records > MAX_TOTAL_RECORDS {
            return Err(invalid());
        }
        let mut records = BTreeSet::new();
        for record in export.records {
            if !crate::installation::valid_digest(&record.identity_sha256)
                || !crate::installation::valid_digest(&record.record_digest)
                || record.size > MAX_RECORD_BYTES
                || !records.insert((record.identity_sha256.clone(), record.record))
            {
                return Err(invalid());
            }
            // Empty and receipt-only files consume identity without settlement.
            identities.insert(record.identity_sha256);
        }
    }
    let mut canonical = request.clone();
    canonical.journals.sort_by_key(|journal| journal.source_id);
    Ok(Prepared {
        manifest: serde_json::to_string(&canonical).map_err(storage)?,
        identities: serde_json::to_string(&identities).map_err(storage)?,
    })
}

/// Python canonical JSON is compact, sorted, ASCII. Admitted identity strings
/// are printable ASCII; explicit field order avoids map-feature dependence.
fn physical_identity_digest(
    attempt: &ArtifactDataRestoreVersionAttempt,
) -> Result<String, ArtifactDataError> {
    #[derive(Serialize)]
    struct Identity<'a> {
        bucket: &'a str,
        key: &'a str,
        owner: &'a str,
        version_id: &'a str,
    }
    let identity = Identity {
        bucket: &attempt.bucket,
        key: &attempt.storage_key,
        owner: &attempt.bucket_owner,
        version_id: &attempt.version_id,
    };
    if [
        identity.bucket,
        identity.key,
        identity.owner,
        identity.version_id,
    ]
    .iter()
    .any(|value| value.is_empty() || !value.bytes().all(|byte| (33..=126).contains(&byte)))
    {
        return Err(invalid());
    }
    Ok(crate::installation::sha256_digest(
        &serde_json::to_vec(&identity).map_err(storage)?,
    ))
}

pub(crate) async fn persist_on(
    transaction: &DatabaseTransaction,
    prepared: Prepared,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(storage)?;
    // A single immutable row makes the cutover atomic. Competing first
    // imports lose the uniqueness race, never replace the existing record.
    let existing = transaction.query_one_raw(Statement::from_string(
        backend.db_backend(),
        "SELECT manifest_json,identity_digests_json FROM module_artifact_data_restore_version_history WHERE singleton=1",
    )).await.map_err(storage)?;
    if let Some(row) = existing {
        if row
            .try_get::<String>("", "manifest_json")
            .map_err(storage)?
            == prepared.manifest
            && row
                .try_get::<String>("", "identity_digests_json")
                .map_err(storage)?
                == prepared.identities
        {
            return Ok(());
        }
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_data_restore_version_history
            (singleton,manifest_json,identity_digests_json,recorded_at) VALUES (1,{},{},{})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.lease_now_sql()
            ),
            vec![prepared.manifest.into(), prepared.identities.into()],
        ))
        .await
        .map_err(storage)?;
    if inserted.rows_affected() != 1 {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    Ok(())
}

pub(crate) async fn ensure_cutover_on(
    transaction: &DatabaseTransaction,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(storage)?;
    if transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT 1 FROM module_artifact_data_restore_version_history WHERE singleton=1",
        ))
        .await
        .map_err(storage)?
        .is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) async fn ensure_new_identity_on(
    transaction: &DatabaseTransaction,
    attempt: &ArtifactDataRestoreVersionAttempt,
) -> Result<(), ArtifactDataError> {
    let digest = physical_identity_digest(attempt)?;
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(storage)?;
    let mark = backend.placeholder(1);
    let absent = match backend {
        SupportedBackend::Postgres => {
            format!("NOT jsonb_exists(identity_digests_json::jsonb,{mark})")
        }
        SupportedBackend::Sqlite => format!(
            "NOT EXISTS (SELECT 1 FROM json_each(identity_digests_json) WHERE type='text' AND value={mark})"
        ),
    };
    if transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT 1 FROM module_artifact_data_restore_version_history WHERE singleton=1 AND {absent}"),
        vec![digest.into()],
    )).await.map_err(storage)?.is_none() {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::SchemaManager;
    use serde_json::json;

    fn attempt() -> ArtifactDataRestoreVersionAttempt {
        ArtifactDataRestoreVersionAttempt {
            attempt_id: Uuid::new_v4(),
            executor_id: Uuid::new_v4(),
            bucket_owner: "123456789012".into(),
            bucket: "fixture-bucket".into(),
            region: "eu-west-1".into(),
            storage_key: "fixture/key".into(),
            version_id: "v\"\\/~".into(),
            delete_marker: false,
            plan_digest: format!("sha256:{}", "a".repeat(64)),
            fence_digest: format!("sha256:{}", "b".repeat(64)),
            deployment_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    fn request(hash: &str) -> ArtifactDataRestoreVersionHistoryImport {
        ArtifactDataRestoreVersionHistoryImport {
            evidence_id: Uuid::new_v4(),
            evidence_digest: format!("sha256:{}", "d".repeat(64)),
            attestor_id: Uuid::new_v4(),
            journals: vec![ArtifactDataRestoreVersionJournalExport {
                source_id: Uuid::new_v4(),
                raw_export: json!({
                    "schema":"rustok-aws-s3-version-journal-export-v1",
                    "seal_digest":format!("sha256:{}", "e".repeat(64)), "seal_size":0,
                    "records":[{"identity_sha256":hash,"record":"receipt",
                        "record_digest":format!("sha256:{}", "f".repeat(64)), "size":0}]
                })
                .to_string(),
            }],
        }
    }

    #[test]
    fn identity_matches_python_and_ignores_dispatch_metadata() {
        let mut attempt = attempt();
        let expected = "sha256:ab9ec9eb7cf79b57f7191d52149df411143fd964399f7f3f06fe96537ca3796d";
        assert_eq!(physical_identity_digest(&attempt).unwrap(), expected);
        attempt.region = "us-east-1".into();
        attempt.executor_id = Uuid::new_v4();
        attempt.attempt_id = Uuid::new_v4();
        attempt.delete_marker = true;
        assert_eq!(physical_identity_digest(&attempt).unwrap(), expected);
        attempt.version_id.push('x');
        assert_ne!(physical_identity_digest(&attempt).unwrap(), expected);
    }

    #[test]
    fn partial_receipt_and_duplicate_sources_are_not_lost() {
        let hash = physical_identity_digest(&attempt()).unwrap();
        let mut request = request(&hash);
        assert_eq!(
            prepare(&request).unwrap().identities,
            json!([hash]).to_string()
        );
        request.journals.push(request.journals[0].clone());
        assert!(prepare(&request).is_err());
        request.journals.pop();
        request.journals[0].raw_export = request.journals[0].raw_export.replace(
            "\"record\":\"receipt\"",
            "\"record\":\"intent\",\"record\":\"receipt\"",
        );
        assert!(prepare(&request).is_err());
    }

    #[tokio::test]
    async fn cutover_is_atomic_permanent_and_blocks_consumed_hash() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == "m20261212_000317_restore_version_history")
            .unwrap();
        migration.up(&SchemaManager::new(&db)).await.unwrap();
        let mut attempt = attempt();
        let request = request(&physical_identity_digest(&attempt).unwrap());
        let tx = db.begin().await.unwrap();
        assert!(ensure_new_identity_on(&tx, &attempt).await.is_err());
        persist_on(&tx, prepare(&request).unwrap()).await.unwrap();
        tx.rollback().await.unwrap();
        let tx = db.begin().await.unwrap();
        assert!(ensure_cutover_on(&tx).await.is_err());
        persist_on(&tx, prepare(&request).unwrap()).await.unwrap();
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        ensure_cutover_on(&tx).await.unwrap();
        assert!(ensure_new_identity_on(&tx, &attempt).await.is_err());
        attempt.region = "us-east-1".into();
        assert!(ensure_new_identity_on(&tx, &attempt).await.is_err());
        attempt.version_id = "new-version".into();
        ensure_new_identity_on(&tx, &attempt).await.unwrap();
        persist_on(&tx, prepare(&request).unwrap()).await.unwrap();
        let mut conflicting = request;
        conflicting.evidence_id = Uuid::new_v4();
        assert_eq!(
            persist_on(&tx, prepare(&conflicting).unwrap()).await,
            Err(ArtifactDataError::IdempotencyConflict)
        );
        tx.commit().await.unwrap();
        for sql in [
            "DELETE FROM module_artifact_data_restore_version_history",
            "UPDATE module_artifact_data_restore_version_history SET identity_digests_json='[]'",
            "INSERT OR REPLACE INTO module_artifact_data_restore_version_history SELECT * FROM module_artifact_data_restore_version_history",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err());
        }
    }
}
