//! Owner-local, read-only inventory of listed Media objects and unresolved PUTs.
//! An observation is not a snapshot, quiescence certificate, or delete authority.

use std::{collections::BTreeMap, time::Duration};

use chrono::{DateTime, Utc};
use object_store::{ObjectMeta, ObjectStoreExt, path::Path};
use rustok_core::migrations::{RestoredOwnerReferenceObservation, observe_restored_database};
use rustok_storage::{ObjectZone, StorageRuntime};
use sea_orm::{
    AccessMode, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbBackend,
    EntityTrait, IsolationLevel, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio_stream::StreamExt;
use uuid::Uuid;

use crate::{
    dto::DEFAULT_MAX_SIZE,
    entities::{asset, blob, object_write_intent as intent, upload_session as session},
    error::{MediaError, Result},
    lifecycle::{AssetState, BlobState},
    service::{owned_blob_path, owned_staging_path, parse_media_key},
};

const BATCH_SIZE: usize = 100;
const INVENTORY_IO_TIMEOUT: Duration = Duration::from_secs(30);

// Bound each provider wait without imposing a total scan deadline or
// mistaking a timed-out LIST for the end of the inventory.
async fn inventory_io_before<T>(
    timeout: Duration,
    operation: impl std::future::Future<Output = object_store::Result<T>>,
) -> object_store::Result<T> {
    tokio::time::timeout(timeout, operation)
        .await
        .map_err(|_| object_store::Error::Generic {
            store: "Media",
            source: Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Media inventory storage operation timed out",
            )),
        })?
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryFinding {
    BlobTracked,
    ReadyBlobMissing,
    BlobSizeMismatch,
    BlobChecksumVerified,
    BlobChecksumMismatch,
    BlobChecksumProbeError,
    BlobChecksumBodyMismatch,
    BlobChecksumInvalidMetadata,
    DeletedBlobVisible,
    WriteIntentTracked,
    StagingTracked,
    CleanedStagingVisible,
    UntrackedCandidate,
    NoncanonicalKey,
    MetadataConflict,
    OutOfScope,
}

#[derive(Debug, Serialize)]
pub struct InventoryObject {
    pub key: String,
    pub bytes: u64,
    pub last_modified: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnconfirmedPutObservation {
    Visible,
    NotFound,
    ProbeError,
    NoncanonicalKey,
}

#[derive(Debug, Serialize)]
pub struct UnconfirmedPut {
    pub id: Uuid,
    pub key: Option<String>,
    pub created_at: DateTime<chrono::FixedOffset>,
    pub observation: UnconfirmedPutObservation,
}

#[derive(Debug, Serialize)]
pub struct MediaStorageInventory {
    pub tenant_id: Uuid,
    pub inspected: u64,
    pub verify_checksums: bool,
    pub counts: BTreeMap<InventoryFinding, u64>,
    pub bytes_by_finding: BTreeMap<InventoryFinding, u64>,
    // Per-finding samples, capped independently; no reliance on list ordering.
    pub samples: BTreeMap<InventoryFinding, Vec<InventoryObject>>,
    pub sample_limit_per_finding: u64,
    pub unconfirmed_put_count: u64,
    pub unconfirmed_put_samples: Vec<UnconfirmedPut>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

impl MediaStorageInventory {
    fn observe(&mut self, finding: InventoryFinding, meta: ObjectMeta) {
        self.inspected += 1;
        *self.counts.entry(finding).or_default() += 1;
        if finding != InventoryFinding::OutOfScope {
            let bytes = self.bytes_by_finding.entry(finding).or_default();
            *bytes = bytes.saturating_add(meta.size);
        }
        // Never expose a key returned outside the requested tenant prefix.
        if matches!(
            finding,
            InventoryFinding::BlobTracked
                | InventoryFinding::BlobChecksumVerified
                | InventoryFinding::StagingTracked
                | InventoryFinding::OutOfScope
        ) {
            return;
        }
        let samples = self.samples.entry(finding).or_default();
        if (samples.len() as u64) < self.sample_limit_per_finding {
            samples.push(InventoryObject {
                key: meta.location.to_string(),
                bytes: meta.size,
                last_modified: meta.last_modified,
            });
        }
    }
}

fn canonical_id(tenant: Uuid, zone: ObjectZone, key: &str) -> Option<Uuid> {
    parse_media_key(tenant, zone, key).map(|key| key.id)
}

// Read only a canonical, size-matched Ready blob. A failed GET or timeout
// is not evidence of a checksum mismatch or authority to change lifecycle.
async fn verify_blob_checksum(
    storage: &StorageRuntime,
    meta: &ObjectMeta,
    row: &blob::Model,
) -> InventoryFinding {
    if meta.size == 0
        || meta.size > DEFAULT_MAX_SIZE
        || row.checksum_sha256.len() != 64
        || !row
            .checksum_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return InventoryFinding::BlobChecksumInvalidMetadata;
    }

    let observation = tokio::time::timeout(INVENTORY_IO_TIMEOUT, async {
        let result = match storage.objects.get(&meta.location).await {
            Ok(result) => result,
            Err(_) => return InventoryFinding::BlobChecksumProbeError,
        };
        if result.meta.location != meta.location
            || result.meta.size != meta.size
            || result.range != (0..meta.size)
        {
            return InventoryFinding::BlobChecksumBodyMismatch;
        }

        let mut digest = Sha256::new();
        let mut remaining = meta.size;
        let mut stream = result.into_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(_) => return InventoryFinding::BlobChecksumProbeError,
            };
            let length = chunk.len() as u64;
            if length > remaining {
                return InventoryFinding::BlobChecksumBodyMismatch;
            }
            remaining -= length;
            digest.update(&chunk);
        }
        if remaining != 0 {
            return InventoryFinding::BlobChecksumBodyMismatch;
        }
        if hex::encode(digest.finalize()).eq_ignore_ascii_case(&row.checksum_sha256) {
            InventoryFinding::BlobChecksumVerified
        } else {
            InventoryFinding::BlobChecksumMismatch
        }
    })
    .await;
    observation.unwrap_or(InventoryFinding::BlobChecksumProbeError)
}

async fn inspect_batch(
    db: &DatabaseConnection,
    storage: &StorageRuntime,
    zone: ObjectZone,
    prefix: &str,
    batch: Vec<ObjectMeta>,
    report: &mut MediaStorageInventory,
) -> Result<()> {
    let keys: Vec<String> = batch
        .iter()
        .filter(|meta| meta.location.as_ref().starts_with(prefix))
        .map(|meta| meta.location.to_string())
        .collect();
    if keys.is_empty() {
        for meta in batch {
            report.observe(InventoryFinding::OutOfScope, meta);
        }
        return Ok(());
    }

    let ids: Vec<Uuid> = keys
        .iter()
        .filter_map(|key| canonical_id(report.tenant_id, zone, key))
        .collect();

    // Observe intents before blobs: successful publication consumes the
    // former and creates the latter in a single SQL transaction.
    // No cross-store atomic snapshot is claimed even with this ordering.
    let intents = intent::Entity::find()
        .filter(
            Condition::any()
                .add(intent::Column::ObjectKey.is_in(keys.iter().cloned()))
                .add(intent::Column::Id.is_in(ids.iter().copied())),
        )
        .all(db)
        .await?;
    let blobs = blob::Entity::find()
        .filter(
            Condition::any()
                .add(blob::Column::ObjectKey.is_in(keys.iter().cloned()))
                .add(blob::Column::Id.is_in(ids.iter().copied())),
        )
        .all(db)
        .await?;
    let owners = if blobs.is_empty() {
        Vec::new()
    } else {
        asset::Entity::find()
            .filter(asset::Column::Id.is_in(blobs.iter().map(|row| row.asset_id)))
            .all(db)
            .await?
    };
    let sessions = session::Entity::find()
        .filter(
            Condition::any()
                .add(session::Column::StagingKey.is_in(keys.iter().cloned()))
                .add(session::Column::Id.is_in(ids.iter().copied())),
        )
        .all(db)
        .await?;

    for meta in batch {
        let raw = meta.location.as_ref();
        let finding = if !raw.starts_with(prefix) {
            InventoryFinding::OutOfScope
        } else {
            let id = canonical_id(report.tenant_id, zone, raw);
            let write = intents.iter().find(|row| row.object_key == raw);
            let published = blobs.iter().find(|row| row.object_key == raw);
            let staging = sessions.iter().find(|row| row.staging_key == raw);
            let foreign_or_wrong_id = write
                .is_some_and(|row| row.tenant_id != report.tenant_id || id != Some(row.id))
                || published.is_some_and(|row| {
                    row.tenant_id != report.tenant_id
                        || id != Some(row.id)
                        || !owners.iter().any(|owner| {
                            owner.id == row.asset_id && owned_blob_path(row, owner).is_ok()
                        })
                })
                || staging.is_some_and(|row| {
                    row.tenant_id != report.tenant_id
                        || id != Some(row.id)
                        || owned_staging_path(row).is_err()
                });
            let identity_at_another_key = id.is_some_and(|id| {
                intents
                    .iter()
                    .any(|row| row.id == id && row.object_key != raw)
                    || blobs
                        .iter()
                        .any(|row| row.id == id && row.object_key != raw)
                    || sessions
                        .iter()
                        .any(|row| row.id == id && row.staging_key != raw)
            });
            if foreign_or_wrong_id
                || identity_at_another_key
                || (zone == ObjectZone::Objects && staging.is_some())
                || (zone == ObjectZone::Staging && (published.is_some() || write.is_some()))
            {
                InventoryFinding::MetadataConflict
            } else if id.is_none() {
                InventoryFinding::NoncanonicalKey
            } else if let Some(row) = published {
                if row.state == BlobState::Deleted.as_str() {
                    InventoryFinding::DeletedBlobVisible
                } else if u64::try_from(row.size).ok() != Some(meta.size) {
                    InventoryFinding::BlobSizeMismatch
                } else if report.verify_checksums && row.state == BlobState::Ready.as_str() {
                    verify_blob_checksum(storage, &meta, row).await
                } else {
                    InventoryFinding::BlobTracked
                }
            } else if write.is_some() {
                InventoryFinding::WriteIntentTracked
            } else if let Some(row) = staging {
                if row
                    .staging_deleted_at
                    .is_some_and(|at| at >= row.expires_at)
                {
                    InventoryFinding::CleanedStagingVisible
                } else {
                    InventoryFinding::StagingTracked
                }
            } else {
                InventoryFinding::UntrackedCandidate
            }
        };
        report.observe(finding, meta);
    }
    Ok(())
}

pub(crate) async fn inventory(
    db: &DatabaseConnection,
    storage: &StorageRuntime,
    tenant_id: Uuid,
    sample_limit: u64,
    verify_checksums: bool,
) -> Result<MediaStorageInventory> {
    if tenant_id.is_nil() {
        return Err(MediaError::NilTenantId);
    }
    let started_at = Utc::now();
    let sample_limit = sample_limit.clamp(1, 1000);
    let mut report = MediaStorageInventory {
        tenant_id,
        inspected: 0,
        verify_checksums,
        counts: BTreeMap::new(),
        bytes_by_finding: BTreeMap::new(),
        samples: BTreeMap::new(),
        sample_limit_per_finding: sample_limit,
        unconfirmed_put_count: 0,
        unconfirmed_put_samples: Vec::new(),
        started_at,
        finished_at: started_at,
    };

    // Limit memory, not the number of keys traversed. A sample cap must not
    // silently become an incomplete inventory. Provider list errors fail it.
    for zone in [ObjectZone::Objects, ObjectZone::Staging] {
        let zone_name = match zone {
            ObjectZone::Objects => "objects",
            ObjectZone::Staging => "staging",
        };
        let root = Path::from(format!("media/{zone_name}/tenants/{tenant_id}"));
        let prefix = format!("{root}/");
        let mut stream = storage.objects.list(Some(&root));
        let mut batch = Vec::with_capacity(BATCH_SIZE);
        while let Some(meta) = inventory_io_before(INVENTORY_IO_TIMEOUT, async {
            stream.next().await.transpose()
        })
        .await?
        {
            batch.push(meta);
            if batch.len() == BATCH_SIZE {
                inspect_batch(
                    db,
                    storage,
                    zone,
                    &prefix,
                    std::mem::take(&mut batch),
                    &mut report,
                )
                .await?;
            }
        }
        if !batch.is_empty() {
            inspect_batch(db, storage, zone, &prefix, batch, &mut report).await?;
        }
    }

    // Include unresolved PUTs whose object is absent from LIST as well.
    // HEAD NotFound does not prove an in-flight write cannot appear later.
    let unknown = || {
        intent::Entity::find()
            .filter(intent::Column::TenantId.eq(tenant_id))
            .filter(intent::Column::State.eq("writing"))
    };
    report.unconfirmed_put_count = unknown().count(db).await?;
    let rows = unknown()
        .order_by_asc(intent::Column::UpdatedAt)
        .order_by_asc(intent::Column::Id)
        .limit(sample_limit)
        .all(db)
        .await?;
    for row in rows {
        let canonical =
            canonical_id(tenant_id, ObjectZone::Objects, &row.object_key) == Some(row.id);
        let observation = if !canonical {
            UnconfirmedPutObservation::NoncanonicalKey
        } else {
            match inventory_io_before(
                INVENTORY_IO_TIMEOUT,
                storage.objects.head(&Path::from(row.object_key.as_str())),
            )
            .await
            {
                Ok(_) => UnconfirmedPutObservation::Visible,
                Err(object_store::Error::NotFound { .. }) => UnconfirmedPutObservation::NotFound,
                Err(_) => UnconfirmedPutObservation::ProbeError,
            }
        };
        report.unconfirmed_put_samples.push(UnconfirmedPut {
            id: row.id,
            key: canonical.then_some(row.object_key),
            created_at: row.created_at,
            observation,
        });
    }
    report.finished_at = Utc::now();
    Ok(report)
}

/// Database-first verification of persisted Ready blobs and active asset links.
/// Distinct from LIST-based inventory: absent objects cannot disappear from
/// this observation. The caller fences all database and Storage writers.
#[derive(Debug, Serialize)]
pub struct MediaReadyReferenceVerification {
    pub tenant_id: Uuid,
    pub root_device: Option<u64>,
    pub root_inode: Option<u64>,
    pub recovery_observation: Option<RestoredOwnerReferenceObservation>,
    pub ready_blobs: u64,
    pub blob_findings: BTreeMap<InventoryFinding, u64>,
    pub active_assets: u64,
    pub invalid_active_asset_links: u64,
    pub unconfirmed_put_count: u64,
    pub ready_references_match: bool,
    pub serving_authorized: bool,
}

pub(crate) async fn verify_ready_references(
    db: &DatabaseConnection,
    storage: &StorageRuntime,
    tenant_id: Uuid,
) -> Result<MediaReadyReferenceVerification> {
    if tenant_id.is_nil() {
        return Err(MediaError::NilTenantId);
    }
    storage.verify_original_backend()?;
    #[cfg(unix)]
    let placement = storage.local_storage_placement()?;
    #[cfg(unix)]
    let (root_device, root_inode) = (Some(placement.device), Some(placement.inode));
    #[cfg(not(unix))]
    let (root_device, root_inode) = (None, None);
    let tx = if db.get_database_backend() == DbBackend::Postgres {
        db.begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await?
    } else {
        // The owner supports SQLite fixtures; no mutations are issued.
        db.begin().await?
    };
    let result = async {
        let observed_database = if db.get_database_backend() == DbBackend::Postgres {
            Some(observe_restored_database(&tx).await?)
        } else {
            None
        };
        let mut report = MediaReadyReferenceVerification {
            tenant_id,
            root_device,
            root_inode,
            recovery_observation: None,
            ready_blobs: 0,
            blob_findings: BTreeMap::new(),
            active_assets: 0,
            invalid_active_asset_links: 0,
            unconfirmed_put_count: 0,
            ready_references_match: false,
            serving_authorized: false,
        };
        let mut cursor = None;
        loop {
            let mut query = blob::Entity::find()
                .filter(blob::Column::TenantId.eq(tenant_id))
                .filter(blob::Column::State.eq(BlobState::Ready.as_str()))
                .order_by_asc(blob::Column::Id)
                .limit(BATCH_SIZE as u64);
            if let Some(id) = cursor {
                query = query.filter(blob::Column::Id.gt(id));
            }
            let rows = query.all(&tx).await?;
            if rows.is_empty() {
                break;
            }
            let owners = asset::Entity::find()
                .filter(asset::Column::TenantId.eq(tenant_id))
                .filter(asset::Column::Id.is_in(rows.iter().map(|row| row.asset_id)))
                .all(&tx)
                .await?
                .into_iter()
                .map(|owner| (owner.id, owner))
                .collect::<BTreeMap<_, _>>();
            for row in &rows {
                let finding = match owners
                    .get(&row.asset_id)
                    .and_then(|owner| owned_blob_path(row, owner).ok())
                {
                    None => InventoryFinding::MetadataConflict,
                    Some(path) => {
                        #[cfg(unix)]
                        let safe_path = storage
                            .inspect_local_cleanup_paths(std::slice::from_ref(&path))
                            .await
                            .is_ok();
                        #[cfg(not(unix))]
                        let safe_path = true;
                        if !safe_path {
                            InventoryFinding::MetadataConflict
                        } else {
                            match inventory_io_before(
                                INVENTORY_IO_TIMEOUT,
                                storage.objects.head(&path),
                            )
                            .await
                            {
                                Err(object_store::Error::NotFound { .. }) => {
                                    InventoryFinding::ReadyBlobMissing
                                }
                                Err(_) => InventoryFinding::BlobChecksumProbeError,
                                Ok(meta) if meta.location != path => {
                                    InventoryFinding::MetadataConflict
                                }
                                Ok(meta) if u64::try_from(row.size).ok() != Some(meta.size) => {
                                    InventoryFinding::BlobSizeMismatch
                                }
                                Ok(meta) => verify_blob_checksum(storage, &meta, row).await,
                            }
                        }
                    }
                };
                report.ready_blobs = report.ready_blobs.checked_add(1).ok_or_else(|| {
                    MediaError::Db(sea_orm::DbErr::Custom(
                        "Media ready reference count exceeded".into(),
                    ))
                })?;
                *report.blob_findings.entry(finding).or_default() += 1;
            }
            cursor = rows.last().map(|row| row.id);
        }
        let mut cursor = None;
        loop {
            let mut query = asset::Entity::find()
                .filter(asset::Column::TenantId.eq(tenant_id))
                .filter(asset::Column::LifecycleState.eq(AssetState::Active.as_str()))
                .order_by_asc(asset::Column::Id)
                .limit(BATCH_SIZE as u64);
            if let Some(id) = cursor {
                query = query.filter(asset::Column::Id.gt(id));
            }
            let rows = query.all(&tx).await?;
            if rows.is_empty() {
                break;
            }
            let ids = rows
                .iter()
                .filter_map(|row| row.active_blob_id)
                .collect::<Vec<_>>();
            let blobs = if ids.is_empty() {
                BTreeMap::new()
            } else {
                blob::Entity::find()
                    .filter(blob::Column::TenantId.eq(tenant_id))
                    .filter(blob::Column::Id.is_in(ids))
                    .all(&tx)
                    .await?
                    .into_iter()
                    .map(|row| (row.id, row))
                    .collect::<BTreeMap<_, _>>()
            };
            for owner in &rows {
                report.active_assets = report.active_assets.checked_add(1).ok_or_else(|| {
                    MediaError::Db(sea_orm::DbErr::Custom(
                        "Media active reference count exceeded".into(),
                    ))
                })?;
                if !owner
                    .active_blob_id
                    .and_then(|id| blobs.get(&id))
                    .is_some_and(|row| {
                        row.state == BlobState::Ready.as_str()
                            && owned_blob_path(row, owner).is_ok()
                    })
                {
                    report.invalid_active_asset_links += 1;
                }
            }
            cursor = rows.last().map(|row| row.id);
        }
        report.unconfirmed_put_count = intent::Entity::find()
            .filter(intent::Column::TenantId.eq(tenant_id))
            .filter(intent::Column::State.eq("writing"))
            .count(&tx)
            .await?;
        #[cfg(unix)]
        if storage.local_storage_placement()? != placement {
            return Err(MediaError::Db(sea_orm::DbErr::Custom(
                "Media Local Storage root changed during reference observation".into(),
            )));
        }
        report.ready_references_match = report
            .blob_findings
            .get(&InventoryFinding::BlobChecksumVerified)
            .copied()
            .unwrap_or_default()
            == report.ready_blobs
            && report.invalid_active_asset_links == 0;
        if let (Some(database), Some(root_device), Some(root_inode)) =
            (observed_database, root_device, root_inode)
        {
            report.recovery_observation = Some(RestoredOwnerReferenceObservation {
                owner: "media".to_owned(),
                tenant_id,
                database,
                root_device,
                root_inode,
                verified: report.ready_references_match && report.unconfirmed_put_count == 0,
            });
        }
        Ok::<_, MediaError>(report)
    }
    .await;
    match result {
        Ok(report) => {
            tx.commit().await?;
            Ok(report)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::{ObjectStore, memory::InMemory};

    #[tokio::test]
    async fn inventory_provider_wait_times_out_without_reporting_absence() {
        let result = inventory_io_before(
            Duration::from_millis(10),
            std::future::pending::<object_store::Result<Option<ObjectMeta>>>(),
        )
        .await;
        assert!(matches!(result, Err(object_store::Error::Generic { .. })));

        let store = InMemory::new();
        let path = Path::from("missing");
        let result = inventory_io_before(INVENTORY_IO_TIMEOUT, store.head(&path)).await;
        assert!(matches!(result, Err(object_store::Error::NotFound { .. })));

        let mut stream = ObjectStore::list(&store, None);
        let end = inventory_io_before(INVENTORY_IO_TIMEOUT, async {
            stream.next().await.transpose()
        })
        .await
        .unwrap();
        assert!(end.is_none());
    }
}
