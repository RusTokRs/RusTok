use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, path::Path};
use rustok_storage::{DigestObjectKey, ObjectKey, ObjectScope, ObjectZone, StorageRuntime};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::{
    ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS, ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
    ArtifactBlobGcReport, ArtifactBlobRetentionPolicy, ArtifactBlobStore,
    ControlPlaneInfrastructure, DurableArtifactBlobStore, ModuleArtifactNodeAssignmentWorkItem,
    ModuleInstallationError, SeaOrmArtifactInstallationStore, StagedArtifactBlob,
    installation::{
        BlobGeneration, LegacyBlobCopyAdmission, LegacyBlobCopyReceipt, sha256_digest, valid_digest,
    },
};

/// Durable artifact CAS backed by platform-controlled object storage.
/// The ordinary composition uses digest-derived paths; the explicit owner
/// generation composition resolves immutable physical keys through SQL.
/// Temporary uploads stay in a separate private staging prefix.
#[derive(Clone)]
pub struct StorageArtifactBlobStore {
    storage: StorageRuntime,
    prefix: String,
    infrastructure: ControlPlaneInfrastructure,
    generation_authority: Option<SeaOrmArtifactInstallationStore>,
    // Explicit generation client; no legacy fallback for generation owner I/O.
    generation_storage: Option<StorageRuntime>,
    legacy_effect_authority: Option<crate::ArtifactStorageCutoverService>,
    read_only: bool,
}

impl StorageArtifactBlobStore {
    pub fn new(storage: StorageRuntime) -> Self {
        Self::with_infrastructure(storage, ControlPlaneInfrastructure::default())
    }

    pub fn with_infrastructure(
        storage: StorageRuntime,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        // INVARIANT: the built-in prefix "module-artifact" is guaranteed valid
        Self::with_prefix_and_infrastructure(storage, "module-artifact", infrastructure)
            .expect("the built-in artifact CAS prefix is valid")
    }

    pub fn with_prefix(
        storage: StorageRuntime,
        prefix: impl Into<String>,
    ) -> Result<Self, ModuleInstallationError> {
        Self::with_prefix_and_infrastructure(storage, prefix, ControlPlaneInfrastructure::default())
    }

    pub fn with_prefix_and_infrastructure(
        storage: StorageRuntime,
        prefix: impl Into<String>,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Result<Self, ModuleInstallationError> {
        let prefix = prefix.into().trim_matches('/').to_string();
        // Validate the namespace with the same constructor used for actual
        // CAS keys. The fixed digest is only a syntax probe; no I/O occurs.
        DigestObjectKey::sha256(
            &prefix,
            ObjectScope::Platform,
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        Ok(Self {
            storage,
            prefix,
            infrastructure,
            generation_authority: None,
            generation_storage: None,
            legacy_effect_authority: None,
            read_only: false,
        })
    }

    /// Read-only materialization adapter: cannot stage, publish or delete.
    pub fn for_assignment_reads(storage: StorageRuntime) -> Self {
        let mut store = Self::new(storage);
        store.read_only = true;
        store
    }

    pub(crate) fn with_legacy_effect_authority(
        storage: StorageRuntime,
        infrastructure: ControlPlaneInfrastructure,
        authority: crate::ArtifactStorageCutoverService,
    ) -> Self {
        let mut store = Self::with_infrastructure(storage, infrastructure);
        store.legacy_effect_authority = Some(authority);
        store
    }

    fn require_writable(&self) -> Result<(), ModuleInstallationError> {
        if self.read_only {
            return Err(ModuleInstallationError::Blob(
                "read-only artifact CAS cannot mutate storage".into(),
            ));
        }
        Ok(())
    }

    /// Explicit owner-only composition for generation publication/read.
    /// Do not enable for fleet admission until all readers and GC cut over.
    pub(crate) fn with_generation_authority(
        storage: StorageRuntime,
        generation_storage: StorageRuntime,
        infrastructure: ControlPlaneInfrastructure,
        authority: SeaOrmArtifactInstallationStore,
    ) -> Self {
        let mut store = Self::with_infrastructure(storage, infrastructure);
        store.generation_authority = Some(authority);
        store.generation_storage = Some(generation_storage);
        store
    }

    fn generation_runtime(&self) -> Result<&StorageRuntime, ModuleInstallationError> {
        self.generation_storage.as_ref().ok_or_else(|| {
            ModuleInstallationError::Blob(
                "generation CAS requires an explicit generation storage client".into(),
            )
        })
    }

    fn generation_path(&self, id: Uuid) -> Result<String, ModuleInstallationError> {
        if id.is_nil() {
            return Err(ModuleInstallationError::Blob(
                "nil CAS generation identity".into(),
            ));
        }
        Ok(format!("{}/objects/platform/generations/{id}", self.prefix))
    }

    /// Read the exact owner-issued locator from an authenticated node work
    /// item. The caller must receive it through the authorized agent port;
    /// this storage adapter does not independently authenticate the claim.
    pub async fn get_assignment_verified(
        &self,
        work: &ModuleArtifactNodeAssignmentWorkItem,
    ) -> Result<Vec<u8>, ModuleInstallationError> {
        let assignment = &work.assignment;
        if work.claim_id.is_nil()
            || assignment.active_claim_id != Some(work.claim_id)
            || assignment.observation_revision != work.expected_observation_revision
            || assignment.policy_revision != work.reconciliation.policy_revision
            || !valid_digest(&assignment.release_digest)
            || !valid_digest(&assignment.payload_digest)
        {
            return Err(ModuleInstallationError::Blob(
                "invalid CAS assignment locator".into(),
            ));
        }
        match work.payload_generation_id {
            Some(id) => {
                let key = self.generation_path(id)?;
                let runtime = if self.generation_authority.is_some() {
                    self.generation_runtime()?
                } else {
                    &self.storage
                };
                Self::read_verified_with(runtime, &assignment.payload_digest, &key, None).await
            }
            None if self.generation_authority.is_none() => {
                self.read_verified_path(
                    &assignment.payload_digest,
                    &self.blob_path(&assignment.payload_digest)?,
                )
                .await
            }
            None => Err(ModuleInstallationError::Blob(
                "generation CAS requires an owner locator".into(),
            )),
        }
    }

    async fn read_generation(
        &self,
        digest: &str,
        generation: &BlobGeneration,
        expected_size: Option<u64>,
    ) -> Result<Vec<u8>, ModuleInstallationError> {
        if self.generation_path(generation.id)? != generation.storage_key {
            return Err(ModuleInstallationError::Blob(
                "noncanonical CAS generation key".into(),
            ));
        }
        Self::read_verified_with(
            self.generation_runtime()?,
            digest,
            &generation.storage_key,
            expected_size,
        )
        .await
    }

    async fn publish_generation_bytes(
        &self,
        authority: &SeaOrmArtifactInstallationStore,
        staged: &StagedArtifactBlob,
        bytes: &[u8],
    ) -> Result<(), ModuleInstallationError> {
        let runtime = self.generation_runtime()?;
        let key = self.generation_path(staged.stage_id)?;
        let reservation = authority.reserve_blob_generation(staged, &key).await?;
        if reservation.allocated {
            let mut options = runtime.put_options(&staged.media_type);
            options.mode = PutMode::Create;
            // Do not accept AlreadyExists as ownership of a fresh allocation,
            // and never retry a write to this key after an uncertain result.
            runtime
                .objects
                .put_opts(
                    &Path::from(key.as_str()),
                    bytes::Bytes::copy_from_slice(bytes).into(),
                    options,
                )
                .await
                .map_err(Self::storage_error)?;
        }
        self.read_generation(
            &staged.digest,
            &reservation.generation,
            Some(staged.size_bytes),
        )
        .await?;
        let active = authority
            .publish_blob_generation(staged, &reservation)
            .await?;
        if active != reservation.generation {
            // Another publisher won after this worker reserved its key.
            // Verify the actual winner, never substitute the losing bytes.
            self.read_generation(&staged.digest, &active, Some(staged.size_bytes))
                .await?;
        }
        if authority.active_blob_generation(&staged.digest).await? != Some(active) {
            return Err(ModuleInstallationError::Blob(
                "CAS active generation changed".into(),
            ));
        }
        Ok(())
    }

    /// Prepare one legacy digest for a later coordinated cutover. The
    /// destination stays reserved (not active), even after verification.
    /// This operation never retires or deletes the legacy source and is
    /// not proof that the legacy writers or collectors have drained.
    pub async fn prepare_legacy_blob_generation(
        &self,
        digest: &str,
    ) -> Result<LegacyBlobCopyReceipt, ModuleInstallationError> {
        let authority = self.generation_authority.as_ref().ok_or_else(|| {
            ModuleInstallationError::Blob(
                "legacy CAS copy requires owner generation composition".into(),
            )
        })?;
        let runtime = self.generation_runtime()?;
        let source_key = self.blob_path(digest)?;
        let source = self.read_verified_path(digest, &source_key).await?;
        let size_bytes = u64::try_from(source.len())
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        let receipt = match authority
            .reserve_legacy_blob_copy(digest, size_bytes)
            .await?
        {
            LegacyBlobCopyAdmission::Prepared(receipt) => receipt,
            LegacyBlobCopyAdmission::Allocate(generation) => {
                if self.generation_path(generation.id)? != generation.storage_key {
                    return Err(ModuleInstallationError::Blob(
                        "noncanonical legacy CAS copy destination".into(),
                    ));
                }
                let mut options = runtime.put_options("application/octet-stream");
                options.mode = PutMode::Create;
                runtime
                    .objects
                    .put_opts(
                        &Path::from(generation.storage_key.as_str()),
                        bytes::Bytes::from(source).into(),
                        options,
                    )
                    .await
                    .map_err(Self::storage_error)?;
                // A failed/ambiguous create is never retried at this key.
                // Rehash the actual target and recheck the legacy source
                // before making the durable verification receipt.
                Self::verify_legacy_copy_size(runtime, digest, &generation.storage_key, size_bytes)
                    .await?;
                Self::verify_legacy_copy_size(&self.storage, digest, &source_key, size_bytes)
                    .await?;
                authority
                    .record_legacy_blob_copy(digest, &generation, size_bytes)
                    .await?
            }
        };
        // A concurrent attempt may have won. Replay proves the selected
        // physical bytes, not merely the existence of a SQL receipt.
        Self::verify_legacy_copy_size(
            runtime,
            digest,
            &self.generation_path(receipt.generation_id)?,
            receipt.size_bytes,
        )
        .await?;
        Self::verify_legacy_copy_size(&self.storage, digest, &source_key, receipt.size_bytes)
            .await?;
        Ok(receipt)
    }

    async fn verify_legacy_copy_size(
        runtime: &StorageRuntime,
        digest: &str,
        key: &str,
        expected_size: u64,
    ) -> Result<(), ModuleInstallationError> {
        Self::read_verified_with(runtime, digest, key, Some(expected_size)).await?;
        Ok(())
    }

    /// Explicit generation-mode GC. Only the owner-composed generation store
    /// may invoke this path. The ordinary digest-path worker is unchanged.
    pub async fn reconcile_generation_blobs(
        &self,
        retention: &dyn ArtifactBlobRetentionPolicy,
    ) -> Result<ArtifactBlobGcReport, ModuleInstallationError> {
        let authority = self.generation_authority.as_ref().ok_or_else(|| {
            ModuleInstallationError::Blob(
                "generation GC requires owner generation composition".into(),
            )
        })?;
        let runtime = self.generation_runtime()?;
        let now = self.infrastructure.now();
        let grace_ends = now
            .checked_add_signed(chrono::Duration::seconds(
                ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS,
            ))
            .ok_or_else(|| {
                ModuleInstallationError::Store("CAS GC grace timestamp overflow".into())
            })?;
        let targets = authority.generation_gc_targets().await?;
        let mut report = ArtifactBlobGcReport {
            scanned: targets.len(),
            ..Default::default()
        };
        let mut first_storage_error = None;
        for (digest, generation) in targets {
            if !valid_digest(&digest)
                || self.generation_path(generation.id)? != generation.storage_key
            {
                return Err(ModuleInstallationError::Blob(
                    "noncanonical CAS GC generation locator".into(),
                ));
            }
            if !retention.may_delete(&digest).await? {
                ArtifactBlobGcReport::increment(&mut report.retained_by_policy)?;
                continue;
            }
            let generation_id = Some(generation.id);
            match authority
                .claim_blob_gc_for_generation(&digest, generation_id, now)
                .await?
            {
                ArtifactBlobGcClaimOutcome::Missing => {
                    match authority
                        .mark_blob_gc_for_generation(&digest, generation_id, now, grace_ends)
                        .await?
                    {
                        ArtifactBlobGcMarkOutcome::Marked(_) => {
                            ArtifactBlobGcReport::increment(&mut report.newly_marked)?
                        }
                        ArtifactBlobGcMarkOutcome::AlreadyMarked(_) => {
                            ArtifactBlobGcReport::increment(&mut report.pending_grace)?
                        }
                        ArtifactBlobGcMarkOutcome::AlreadyDeleting(_) => {
                            ArtifactBlobGcReport::increment(&mut report.claim_in_progress)?
                        }
                        ArtifactBlobGcMarkOutcome::Referenced => {
                            ArtifactBlobGcReport::increment(&mut report.referenced)?
                        }
                    }
                }
                ArtifactBlobGcClaimOutcome::Claimed(claim) => {
                    // The claim and irreversible retirement committed together.
                    // A delayed worker can only address this never-reused key.
                    let path = Path::from(generation.storage_key.as_str());
                    let absence = match runtime.objects.delete(&path).await {
                        Ok(()) | Err(object_store::Error::NotFound { .. }) => {
                            crate::collection_absence::confirm_absence(runtime, &path)
                                .await
                                .map_err(|error| ("confirm_absence", error))
                        }
                        Err(error) => Err(("delete", error)),
                    };
                    if let Err((storage_operation, error)) = absence {
                        // Retain this claim, but don't let its provider failure
                        // prevent other independently authorized generations
                        // from making progress. Authority errors still stop the pass.
                        tracing::warn!(
                            %digest, generation_id = %generation.id, revision = claim.revision, storage_operation,
                            "CAS generation remains pending: storage did not confirm collection"
                        );
                        if first_storage_error.is_none() {
                            first_storage_error = Some(Self::storage_error(error));
                        }
                        continue;
                    }
                    if authority
                        .complete_blob_gc_for_generation(&digest, generation_id, claim.revision)
                        .await?
                    {
                        ArtifactBlobGcReport::increment(&mut report.deleted)?;
                    } else {
                        // Another worker completed the same claim (or a newer
                        // claim now exists). Never complete by digest alone.
                        ArtifactBlobGcReport::increment(&mut report.raced_candidates)?;
                    }
                }
                ArtifactBlobGcClaimOutcome::Referenced { revoked } => {
                    ArtifactBlobGcReport::increment(&mut report.referenced)?;
                    if revoked {
                        ArtifactBlobGcReport::increment(&mut report.revoked)?;
                    }
                }
                ArtifactBlobGcClaimOutcome::GraceNotElapsed(_) => {
                    ArtifactBlobGcReport::increment(&mut report.pending_grace)?
                }
                ArtifactBlobGcClaimOutcome::ClaimInProgress(_) => {
                    ArtifactBlobGcReport::increment(&mut report.claim_in_progress)?
                }
            }
        }
        first_storage_error.map_or(Ok(report), Err)
    }

    fn stage_path(
        &self,
        stage_id: Uuid,
        created_at: DateTime<Utc>,
    ) -> Result<String, ModuleInstallationError> {
        ObjectKey::chronological(
            &self.prefix,
            ObjectZone::Staging,
            ObjectScope::Platform,
            created_at,
            stage_id,
            "upload",
        )
        .map(|key| key.to_string())
        .map_err(|error| ModuleInstallationError::Blob(error.to_string()))
    }

    /// A descriptor must identify its own exact canonical staging object,
    /// not an arbitrary path in the shared storage runtime. Recover the date
    /// from the persisted key rather than the current clock (midnight retry).
    fn validated_stage_path<'a>(
        &self,
        staged: &'a StagedArtifactBlob,
    ) -> Result<&'a str, ModuleInstallationError> {
        let invalid =
            || ModuleInstallationError::Blob("invalid artifact staging object key".into());
        let path = staged.staging_object_key.as_deref().ok_or_else(invalid)?;
        let prefix = format!("{}/staging/platform/", self.prefix);
        let suffix = path.strip_prefix(prefix.as_str()).ok_or_else(invalid)?;
        let parts = suffix.split('/').collect::<Vec<_>>();
        let [year, month, day, _, _] = parts.as_slice() else {
            return Err(invalid());
        };
        let created_at = NaiveDate::parse_from_str(&format!("{year}/{month}/{day}"), "%Y/%m/%d")
            .ok()
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .ok_or_else(invalid)?
            .and_utc();
        if self.stage_path(staged.stage_id, created_at)? != path {
            return Err(invalid());
        }
        Ok(path)
    }

    fn blob_path(&self, digest: &str) -> Result<String, ModuleInstallationError> {
        if !valid_digest(digest) {
            return Err(ModuleInstallationError::Blob(
                "artifact CAS digest must be a sha256 digest".into(),
            ));
        }
        DigestObjectKey::sha256(&self.prefix, ObjectScope::Platform, &digest[7..])
            .map(|key| key.to_string())
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))
    }

    fn storage_error(error: object_store::Error) -> ModuleInstallationError {
        ModuleInstallationError::Blob(error.to_string())
    }

    fn verify_bytes(digest: &str, bytes: &[u8]) -> Result<(), ModuleInstallationError> {
        let actual = sha256_digest(bytes);
        if actual != digest {
            return Err(ModuleInstallationError::PayloadDigestMismatch {
                expected: digest.to_string(),
                actual,
            });
        }
        Ok(())
    }

    async fn verify_file(
        digest: &str,
        source: &std::path::Path,
    ) -> Result<u64, ModuleInstallationError> {
        let mut file = tokio::fs::File::open(source)
            .await
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        let mut hasher = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .await
                .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
            if read == 0 {
                break;
            }
            size = size.checked_add(read as u64).ok_or_else(|| {
                ModuleInstallationError::Blob("artifact file size exceeds supported range".into())
            })?;
            hasher.update(&buffer[..read]);
        }
        let actual = format!("sha256:{}", hex::encode(hasher.finalize()));
        if actual != digest {
            return Err(ModuleInstallationError::PayloadDigestMismatch {
                expected: digest.to_string(),
                actual,
            });
        }
        Ok(size)
    }

    async fn stage_bytes(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        bytes: bytes::Bytes,
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        self.require_writable()?;
        if expected_media_type.trim().is_empty() {
            return Err(ModuleInstallationError::Blob(
                "artifact media type is empty".into(),
            ));
        }
        Self::verify_bytes(expected_digest, &bytes)?;
        let stage_id = self.infrastructure.new_id();
        let staging_object_key = self.stage_path(stage_id, self.infrastructure.now())?;
        let stage = StagedArtifactBlob {
            stage_id,
            digest: expected_digest.to_string(),
            media_type: expected_media_type.to_string(),
            size_bytes: bytes.len() as u64,
            staging_object_key: Some(staging_object_key.clone()),
        };
        let mut options = self.storage.put_options(expected_media_type);
        options.mode = PutMode::Create;
        // A collision or ambiguous put does not establish ownership of the
        // physical key. Do not overwrite or compensate with deletion.
        self.storage
            .objects
            .put_opts(&Path::from(staging_object_key), bytes.into(), options)
            .await
            .map_err(Self::storage_error)?;
        Ok(stage)
    }

    async fn read_verified_path(
        &self,
        digest: &str,
        path: &str,
    ) -> Result<Vec<u8>, ModuleInstallationError> {
        Self::read_verified_with(&self.storage, digest, path, None).await
    }

    async fn read_verified_with(
        runtime: &StorageRuntime,
        digest: &str,
        path: &str,
        expected_size: Option<u64>,
    ) -> Result<Vec<u8>, ModuleInstallationError> {
        let result = runtime
            .objects
            .get(&Path::from(path))
            .await
            .map_err(|error| match error {
                object_store::Error::NotFound { .. } => {
                    ModuleInstallationError::BlobNotFound(digest.to_string())
                }
                error => Self::storage_error(error),
            })?;
        let size = result.meta.size;
        if expected_size.is_some_and(|expected| size != expected) {
            return Err(ModuleInstallationError::Blob(
                "artifact size does not match committed metadata".into(),
            ));
        }
        let size = usize::try_from(size).map_err(|_| {
            ModuleInstallationError::Blob("artifact size exceeds supported address range".into())
        })?;
        // Do not preallocate from provider-controlled metadata. Accumulate
        // only received bytes, reject excess before extending, and return
        // allocation failure as an error rather than panicking.
        let mut stream = result.into_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.try_next().await.map_err(Self::storage_error)? {
            if bytes
                .len()
                .checked_add(chunk.len())
                .is_none_or(|end| end > size)
            {
                return Err(ModuleInstallationError::Blob(
                    "artifact body exceeds declared size".into(),
                ));
            }
            bytes.try_reserve(chunk.len()).map_err(|_| {
                ModuleInstallationError::Blob("artifact body allocation failed".into())
            })?;
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() != size {
            return Err(ModuleInstallationError::Blob(
                "artifact body does not match declared size".into(),
            ));
        }
        Self::verify_bytes(digest, &bytes)?;
        Ok(bytes)
    }

    async fn publish_verified(
        &self,
        digest: &str,
        bytes: &[u8],
        media_type: &str,
    ) -> Result<(), ModuleInstallationError> {
        use crate::storage_cutover::{LegacyCasEffectKind, LegacyCasEffectOutcome};
        self.require_writable()?;
        Self::verify_bytes(digest, bytes)?;
        let path = self.blob_path(digest)?;
        let mut options = self.storage.put_options(media_type);
        options.mode = PutMode::Create;
        let effect = match &self.legacy_effect_authority {
            Some(authority) => Some(
                authority
                    .admit_legacy_effect(LegacyCasEffectKind::Put, digest, &path)
                    .await?,
            ),
            None => None,
        };
        let result = self
            .storage
            .objects
            .put_opts(
                &Path::from(path.as_str()),
                bytes::Bytes::copy_from_slice(bytes).into(),
                options,
            )
            .await;
        // Only observed terminal provider responses settle the attempt.
        // Cancellation/unknown errors leave its durable record unresolved.
        let outcome = match &result {
            Ok(_) => Some(LegacyCasEffectOutcome::Success),
            Err(object_store::Error::AlreadyExists { .. }) => {
                Some(LegacyCasEffectOutcome::AlreadyExists)
            }
            Err(object_store::Error::Precondition { .. }) => {
                Some(LegacyCasEffectOutcome::Precondition)
            }
            Err(_) => None,
        };
        if let (Some(authority), Some(effect), Some(outcome)) =
            (&self.legacy_effect_authority, effect, outcome)
        {
            authority
                .record_legacy_effect_returned(effect, outcome)
                .await?;
        }
        let created = match result {
            Ok(_) => true,
            Err(
                object_store::Error::AlreadyExists { .. }
                | object_store::Error::Precondition { .. },
            ) => false,
            Err(error) => return Err(Self::storage_error(error)),
        };
        if !created {
            self.get_verified(digest).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ArtifactBlobStore for StorageArtifactBlobStore {
    async fn put_verified(
        &self,
        digest: &str,
        bytes: &[u8],
    ) -> Result<(), ModuleInstallationError> {
        if self.generation_authority.is_some() {
            return Err(ModuleInstallationError::Blob(
                "generation CAS publication requires a staged owner reservation".into(),
            ));
        }
        self.publish_verified(digest, bytes, "application/octet-stream")
            .await
    }

    async fn get_verified(&self, digest: &str) -> Result<Vec<u8>, ModuleInstallationError> {
        if let Some(authority) = &self.generation_authority {
            let generation = authority
                .active_blob_generation(digest)
                .await?
                .ok_or_else(|| ModuleInstallationError::BlobNotFound(digest.to_owned()))?;
            let bytes = self.read_generation(digest, &generation, None).await?;
            if authority.active_blob_generation(digest).await? != Some(generation) {
                return Err(ModuleInstallationError::Blob(
                    "CAS active generation changed".into(),
                ));
            }
            return Ok(bytes);
        }
        self.read_verified_path(digest, &self.blob_path(digest)?)
            .await
    }
}

#[async_trait]
impl DurableArtifactBlobStore for StorageArtifactBlobStore {
    async fn stage(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        bytes: &[u8],
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        self.stage_bytes(
            expected_digest,
            expected_media_type,
            bytes::Bytes::copy_from_slice(bytes),
        )
        .await
    }

    async fn stage_file(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        source: &std::path::Path,
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        if expected_media_type.trim().is_empty() {
            return Err(ModuleInstallationError::Blob(
                "artifact media type is empty".into(),
            ));
        }
        // Keep the streaming preflight for invalid files, and bound the
        // subsequent buffered read even if the source grows after preflight.
        // The exact buffer handed to storage is verified again by stage_bytes.
        let size_bytes = Self::verify_file(expected_digest, source).await?;
        let read_limit = size_bytes.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::Blob("artifact file size exceeds supported range".into())
        })?;
        let file = tokio::fs::File::open(source)
            .await
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        let mut bytes = Vec::new();
        file.take(read_limit)
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        if bytes.len() as u64 != size_bytes {
            return Err(ModuleInstallationError::Blob(
                "artifact file size changed after verification".into(),
            ));
        }
        self.stage_bytes(expected_digest, expected_media_type, bytes.into())
            .await
    }

    async fn publish(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError> {
        self.require_writable()?;
        let stage_path = self.validated_stage_path(staged)?;
        let bytes = Self::read_verified_with(
            &self.storage,
            &staged.digest,
            stage_path,
            Some(staged.size_bytes),
        )
        .await?;
        if let Some(authority) = &self.generation_authority {
            self.publish_generation_bytes(authority, staged, &bytes)
                .await?;
        } else {
            self.publish_verified(&staged.digest, &bytes, &staged.media_type)
                .await?;
        }
        self.storage
            .objects
            .delete(&Path::from(stage_path))
            .await
            .map_err(Self::storage_error)
    }

    async fn discard(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError> {
        self.require_writable()?;
        let stage_path = self.validated_stage_path(staged)?;
        self.storage
            .objects
            .delete(&Path::from(stage_path))
            .await
            .map_err(Self::storage_error)
    }

    async fn published_digests(&self) -> Result<Vec<String>, ModuleInstallationError> {
        if self.generation_authority.is_some() {
            return Err(ModuleInstallationError::Blob(
                "generation GC inventory is not enabled".into(),
            ));
        }
        let prefix = format!("{}/objects/platform/sha256", self.prefix);
        let objects = self
            .storage
            .objects
            .list(Some(&Path::from(prefix.as_str())))
            .try_collect::<Vec<_>>()
            .await
            .map_err(Self::storage_error)?;
        objects
            .into_iter()
            .map(|object| {
                let path = object.location.to_string();
                let hex = path.rsplit('/').next().ok_or_else(|| {
                    ModuleInstallationError::Blob(
                        "artifact CAS returned an object outside its prefix".into(),
                    )
                })?;
                let digest = format!("sha256:{hex}");
                if self.blob_path(&digest)? != path {
                    return Err(ModuleInstallationError::Blob(
                        "artifact CAS contains a noncanonical content-addressed object key".into(),
                    ));
                }
                Ok(digest)
            })
            .collect()
    }

    async fn delete(&self, digest: &str) -> Result<(), ModuleInstallationError> {
        use crate::storage_cutover::{LegacyCasEffectKind, LegacyCasEffectOutcome};
        self.require_writable()?;
        if self.generation_authority.is_some() {
            return Err(ModuleInstallationError::Blob(
                "generation GC requires an exact physical claim".into(),
            ));
        }
        let path = self.blob_path(digest)?;
        let effect = match &self.legacy_effect_authority {
            Some(authority) => Some(
                authority
                    .admit_legacy_effect(LegacyCasEffectKind::Delete, digest, &path)
                    .await?,
            ),
            None => None,
        };
        let path = Path::from(path);
        let result = self.storage.objects.delete(&path).await;
        let outcome = match &result {
            Ok(_) => Some(LegacyCasEffectOutcome::Success),
            Err(object_store::Error::NotFound { .. }) => Some(LegacyCasEffectOutcome::NotFound),
            Err(_) => None,
        };
        if let (Some(authority), Some(effect), Some(outcome)) =
            (&self.legacy_effect_authority, effect, outcome)
        {
            authority
                .record_legacy_effect_returned(effect, outcome)
                .await?;
        }
        // A terminal delete response, including NotFound, is not absence
        // evidence on its own. If HEAD is inconclusive, leave the claim in
        // place; never retry the delete of a reusable digest key here.
        match result {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(source) => {
                return Err(ModuleInstallationError::BlobCollectionUnconfirmed {
                    operation: "delete",
                    source,
                });
            }
        }
        crate::collection_absence::confirm_absence(&self.storage, &path)
            .await
            .map_err(
                |source| ModuleInstallationError::BlobCollectionUnconfirmed {
                    operation: "confirm_absence",
                    source,
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use rustok_storage::{LocalStorageConfig, StorageRuntime};
    use uuid::Uuid;

    use super::*;

    fn store() -> (StorageArtifactBlobStore, std::path::PathBuf) {
        let directory =
            std::env::temp_dir().join(format!("rustok-artifact-cas-{}", Uuid::new_v4()));
        let storage = StorageRuntime::local(&LocalStorageConfig {
            base_dir: directory.to_string_lossy().into_owned(),
            base_url: "/private".to_string(),
            fsync: false,
        })
        .expect("local storage runtime");
        (StorageArtifactBlobStore::new(storage), directory)
    }

    #[test]
    fn cas_prefix_admission_uses_canonical_key_policy() {
        let storage = StorageRuntime::in_memory();
        let digest = sha256_digest(b"payload");
        for prefix in ["", "/", "Uppercase", "two/segments", "con", "com1", "lpt9"] {
            assert!(StorageArtifactBlobStore::with_prefix(storage.clone(), prefix).is_err());
        }
        assert!(StorageArtifactBlobStore::with_prefix(storage.clone(), "a".repeat(65)).is_err());
        // Preserve the existing leading/trailing slash normalization.
        let store = StorageArtifactBlobStore::with_prefix(storage, "/custom-cas/").unwrap();
        assert_eq!(
            store.blob_path(&digest).unwrap(),
            DigestObjectKey::sha256("custom-cas", ObjectScope::Platform, &digest[7..])
                .unwrap()
                .to_string()
        );
    }

    #[tokio::test]
    async fn publishes_digest_derived_object_and_rechecks_the_read() {
        let (store, directory) = store();
        let payload = b"durable artifact payload";
        let digest = sha256_digest(payload);
        let staged = store
            .stage(&digest, "application/vnd.rustok.rhai.source.v1", payload)
            .await
            .expect("stage artifact");
        let staging_key = staged
            .staging_object_key
            .as_deref()
            .expect("durable staging key");
        assert!(staging_key.starts_with("module-artifact/staging/platform/20"));
        assert!(staging_key.ends_with(&format!("/{}.upload", staged.stage_id)));
        store.publish(&staged).await.expect("publish artifact");

        assert_eq!(
            store.get_verified(&digest).await.expect("read artifact"),
            payload
        );
        assert_eq!(
            store.published_digests().await.expect("list published"),
            vec![digest]
        );
        if directory.exists() {
            tokio::fs::remove_dir_all(directory)
                .await
                .expect("remove test storage");
        }
    }

    struct FixedClock(DateTime<Utc>);

    impl crate::infrastructure::ControlPlaneClock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }

    struct FixedId(Uuid);

    impl crate::infrastructure::ControlPlaneIdGenerator for FixedId {
        fn new_id(&self) -> Uuid {
            self.0
        }
    }

    #[tokio::test]
    async fn staging_collision_preserves_original_bytes_for_both_upload_paths() {
        let (mut store, directory) = store();
        let now = DateTime::parse_from_rfc3339("2026-07-20T12:00:00Z")
            .expect("fixed time")
            .with_timezone(&Utc);
        store.infrastructure = ControlPlaneInfrastructure::new(
            std::sync::Arc::new(FixedClock(now)),
            std::sync::Arc::new(FixedId(Uuid::new_v4())),
        );
        let original = b"original";
        let other = b"replacement";
        let original_digest = sha256_digest(original);
        let other_digest = sha256_digest(other);
        let staged = store
            .stage(&original_digest, "application/octet-stream", original)
            .await
            .expect("first stage");

        assert!(
            store
                .stage(&other_digest, "application/octet-stream", other)
                .await
                .is_err()
        );
        let source = directory.join("source");
        tokio::fs::write(&source, other).await.expect("source");
        assert!(
            store
                .stage_file(&other_digest, "application/octet-stream", &source)
                .await
                .is_err()
        );
        store
            .publish(&staged)
            .await
            .expect("original stage remains");
        assert_eq!(
            store
                .get_verified(&original_digest)
                .await
                .expect("original"),
            original
        );
        tokio::fs::remove_dir_all(directory).await.expect("cleanup");
    }

    #[tokio::test]
    async fn staged_publication_rejects_provider_size_and_digest_drift() {
        let store = StorageArtifactBlobStore::new(StorageRuntime::in_memory());
        let payload = b"original";
        let digest = sha256_digest(payload);
        let staged = store
            .stage(&digest, "application/octet-stream", payload)
            .await
            .unwrap();
        let key = Path::from(staged.staging_object_key.as_deref().unwrap());
        for corrupt in [
            bytes::Bytes::from_static(b"longer than original"),
            bytes::Bytes::from_static(b"short"),
            bytes::Bytes::from_static(b"changed!"),
        ] {
            store
                .storage
                .objects
                .put(&key, corrupt.clone().into())
                .await
                .unwrap();
            assert!(store.publish(&staged).await.is_err());
            assert!(matches!(
                store.get_verified(&digest).await,
                Err(ModuleInstallationError::BlobNotFound(_))
            ));
            assert_eq!(
                store
                    .storage
                    .objects
                    .get(&key)
                    .await
                    .unwrap()
                    .bytes()
                    .await
                    .unwrap(),
                corrupt
            );
        }
        store
            .storage
            .objects
            .put(&key, bytes::Bytes::from_static(payload).into())
            .await
            .unwrap();
        store.publish(&staged).await.unwrap();
        assert_eq!(store.get_verified(&digest).await.unwrap(), payload);
        assert!(matches!(
            store.storage.objects.head(&key).await,
            Err(object_store::Error::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn staging_descriptor_cannot_target_another_stage_or_published_object() {
        let (store, directory) = store();
        let payload = b"same content";
        let digest = sha256_digest(payload);
        let first = store
            .stage(&digest, "application/octet-stream", payload)
            .await
            .expect("first");
        let second = store
            .stage(&digest, "application/octet-stream", payload)
            .await
            .expect("second");
        store
            .put_verified(&digest, payload)
            .await
            .expect("published");
        let mut forged = first.clone();
        for path in [
            second.staging_object_key.clone().expect("second key"),
            store.blob_path(&digest).expect("published key"),
        ] {
            forged.staging_object_key = Some(path);
            assert!(store.publish(&forged).await.is_err());
            assert!(store.discard(&forged).await.is_err());
        }
        store.discard(&first).await.expect("discard first");
        store.publish(&second).await.expect("publish second");
        assert_eq!(store.get_verified(&digest).await.expect("read"), payload);
        tokio::fs::remove_dir_all(directory).await.expect("cleanup");
    }

    #[tokio::test]
    async fn inventory_rejects_digest_under_noncanonical_shard() {
        let (store, directory) = store();
        let payload = b"orphan";
        let digest = sha256_digest(payload);
        let path = format!(
            "module-artifact/objects/platform/sha256/zz/zz/{}",
            &digest[7..]
        );
        store
            .storage
            .objects
            .put_opts(
                &Path::from(path),
                bytes::Bytes::from_static(payload).into(),
                store.storage.put_options("application/octet-stream"),
            )
            .await
            .expect("inject noncanonical object");
        assert!(store.published_digests().await.is_err());
        tokio::fs::remove_dir_all(directory).await.expect("cleanup");
    }

    #[tokio::test]
    async fn rejects_payload_before_it_can_enter_staging() {
        let (store, directory) = store();
        let error = store
            .stage(
                "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
                "application/vnd.rustok.rhai.source.v1",
                b"tampered",
            )
            .await
            .expect_err("digest mismatch must fail");

        assert!(matches!(
            error,
            ModuleInstallationError::PayloadDigestMismatch { .. }
        ));
        if directory.exists() {
            tokio::fs::remove_dir_all(directory)
                .await
                .expect("remove test storage");
        }
    }
}
