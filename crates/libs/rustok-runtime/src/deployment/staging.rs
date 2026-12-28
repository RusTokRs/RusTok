//! Bounded, non-executable download into the existing deployment cache.
//! A cache entry is inert: the owner and rollout still authorize any use.
use super::*;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

/// An unfinished private download. Cancellation removes only its own temporary
/// file; a crashed process may leave a private `.pending` file, never a cache hit.
pub struct NativeArtifactStage {
    layout: InstanceLayout,
    target: PathBuf,
    pending: PathBuf,
    output: Option<tokio::fs::File>,
    digest: String,
    bytes: u64,
    remaining: u64,
    hash: Sha256,
    failed: bool,
}

/// A complete byte-verified download. Publish only after the caller rechecks
/// its independent owner authority. It does not authorize a role or process.
pub struct VerifiedNativeArtifactStage(NativeArtifactStage);

fn cache_target(
    layout: &InstanceLayout,
    digest: &str,
    bytes: u64,
) -> Result<PathBuf, RoleMaterializationError> {
    if bytes == 0 || bytes > MAX_DEPLOYMENT_ARTIFACT_BYTES {
        return Err(RoleMaterializationError::ArtifactTooLarge);
    }
    let observed = crate::inspect_instance_layout(layout.root().to_string_lossy(), layout.root())?;
    if &observed != layout {
        return Err(RoleMaterializationError::InvalidRequest);
    }
    let target = layout.deployment_cache_entry(digest)?;
    crate::layout::reject_managed_links(layout.root(), &target)?;
    Ok(target)
}

/// An existing cache entry must match exact length and digest. Never repair or
/// overwrite an unexpected entry, including a managed link.
pub fn verified_native_cache_entry(
    layout: &InstanceLayout,
    digest: &str,
    bytes: u64,
) -> Result<bool, RoleMaterializationError> {
    let target = cache_target(layout, digest, bytes)?;
    match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.len() != bytes || !metadata.is_file() || metadata.file_type().is_symlink() {
                return Err(RoleMaterializationError::UnsafeStagedArtifact(
                    target.display().to_string(),
                ));
            }
            verify_native_artifact_digest(&target, digest)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(&target, error)),
    }
}

impl NativeArtifactStage {
    pub fn begin(
        layout: &InstanceLayout,
        digest: &str,
        bytes: u64,
    ) -> Result<Self, RoleMaterializationError> {
        let target = cache_target(layout, digest, bytes)?;
        let parent = target
            .parent()
            .ok_or(RoleMaterializationError::InvalidRequest)?;
        fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        crate::layout::reject_managed_links(layout.root(), &target)?;
        let pending = parent.join(format!(".{}.pending", Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&pending)
            .map_err(|error| io_error(&pending, error))?;
        Ok(Self {
            layout: layout.clone(),
            target,
            pending,
            output: Some(tokio::fs::File::from_std(file)),
            digest: digest.into(),
            bytes,
            remaining: bytes,
            hash: Sha256::new(),
            failed: false,
        })
    }

    pub async fn append(&mut self, bytes: &[u8]) -> Result<(), RoleMaterializationError> {
        if self.failed {
            return Err(RoleMaterializationError::InvalidRequest);
        }
        self.failed = true;
        self.remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or(RoleMaterializationError::ArtifactTooLarge)?;
        self.output
            .as_mut()
            .ok_or(RoleMaterializationError::InvalidRequest)?
            .write_all(bytes)
            .await
            .map_err(|error| io_error(&self.pending, error))?;
        self.hash.update(bytes);
        self.failed = false;
        Ok(())
    }

    pub async fn finish(mut self) -> Result<VerifiedNativeArtifactStage, RoleMaterializationError> {
        let received = format!("sha256:{}", hex::encode(self.hash.clone().finalize()));
        if self.failed || self.remaining != 0 || received != self.digest {
            return Err(RoleMaterializationError::DigestMismatch {
                expected: self.digest.clone(),
                received,
            });
        }
        let mut file = self
            .output
            .take()
            .ok_or(RoleMaterializationError::InvalidRequest)?;
        file.flush()
            .await
            .map_err(|error| io_error(&self.pending, error))?;
        file.sync_all()
            .await
            .map_err(|error| io_error(&self.pending, error))?;
        drop(file);
        Ok(VerifiedNativeArtifactStage(self))
    }
}

impl VerifiedNativeArtifactStage {
    /// Atomic no-replace publication. Concurrent exact writers may converge,
    /// but an invalid cached entry is never removed or overwritten.
    pub fn publish(self) -> Result<(), RoleMaterializationError> {
        let stage = &self.0;
        cache_target(&stage.layout, &stage.digest, stage.bytes)?;
        crate::layout::reject_managed_links(stage.layout.root(), &stage.pending)?;
        let pending_metadata = fs::symlink_metadata(&stage.pending)
            .map_err(|error| io_error(&stage.pending, error))?;
        if pending_metadata.len() != stage.bytes {
            return Err(RoleMaterializationError::ArtifactTooLarge);
        }
        verify_native_artifact_digest(&stage.pending, &stage.digest)?;
        match fs::hard_link(&stage.pending, &stage.target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if verified_native_cache_entry(&stage.layout, &stage.digest, stage.bytes)? {
                    Ok(())
                } else {
                    Err(io_error(&stage.target, error))
                }
            }
            Err(error) => Err(io_error(&stage.target, error)),
        }
    }
}

impl Drop for NativeArtifactStage {
    fn drop(&mut self) {
        // Close the pending handle before cleanup (also on Windows).
        drop(self.output.take());
        if let Err(error) = fs::remove_file(&self.pending) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("native download temporary file cleanup failed");
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{InstancePlacement, prepare_instance_layout};

    fn fixture() -> (tempfile::TempDir, InstanceLayout) {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstanceLayout::resolve(
            InstancePlacement::new(dir.path().join("host").display().to_string()),
            dir.path(),
        )
        .unwrap();
        prepare_instance_layout(&layout).unwrap();
        (dir, layout)
    }

    #[tokio::test]
    async fn cache_is_atomic_bounded_and_restart_safe() {
        let (_dir, layout) = fixture();
        let input = b"real executable fixture bytes";
        let digest = format!("sha256:{}", hex::encode(Sha256::digest(input)));
        let bytes = input.len() as u64;
        let path = layout.deployment_cache_entry(&digest).unwrap();
        let mut stage = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        stage.append(&input[..6]).await.unwrap();
        assert!(!path.exists());
        assert!(stage.finish().await.is_err());
        assert!(!path.exists());
        let mut stage = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        assert!(stage.append(&[0; 64]).await.is_err());
        drop(stage);
        let mut stage = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        stage.append(&vec![0; input.len()]).await.unwrap();
        assert!(stage.finish().await.is_err());
        let mut stage = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        stage.append(input).await.unwrap();
        let sealed = stage.finish().await.unwrap();
        assert!(!path.exists());
        let mut other = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        other.append(input).await.unwrap();
        sealed.publish().unwrap();
        other.finish().await.unwrap().publish().unwrap();
        assert!(verified_native_cache_entry(&layout, &digest, bytes).unwrap());
        assert_eq!(fs::read(&path).unwrap(), input);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        // The existing assignment materializer consumes the cache entry,
        // not a second layout or an OCI manifest digest.
        let request = RoleMaterializationRequest {
            operation_id: Uuid::new_v4(),
            role: "api".into(),
            bundle_digest: format!("sha256:{}", "b".repeat(64)),
            artifact_digest: digest.clone(),
        };
        let receipt = materialize_role(&layout, request.clone()).unwrap();
        assert!(!receipt.resumed);
        assert_eq!(
            fs::read(Path::new(&receipt.materialization_path).join(ARTIFACT_FILE)).unwrap(),
            input
        );
        assert!(materialize_role(&layout, request.clone()).unwrap().resumed);
        assert!(verify_materialized_role(&layout, &request).unwrap().resumed);
        // A different operation cannot borrow the first operation's receipt;
        // read-only verification cannot synthesize its missing journal.
        let mut foreign = request.clone();
        foreign.operation_id = Uuid::new_v4();
        assert!(verify_materialized_role(&layout, &foreign).is_err());
        assert!(
            !layout
                .deployment_operation_journal(&foreign.operation_id.to_string())
                .unwrap()
                .exists()
        );
        let journal = layout
            .deployment_operation_journal(&request.operation_id.to_string())
            .unwrap()
            .join("api.json");
        fs::remove_file(&journal).unwrap();
        assert!(verify_materialized_role(&layout, &request).is_err());
        assert!(!journal.exists());
        assert!(materialize_role(&layout, request.clone()).unwrap().resumed);
        assert!(verify_materialized_role(&layout, &request).is_ok());
        let saved = fs::read(&journal).unwrap();
        fs::write(&journal, vec![b' '; MAX_ROLE_RECEIPT_BYTES as usize + 1]).unwrap();
        assert!(verify_materialized_role(&layout, &request).is_err());
        assert_eq!(
            fs::metadata(&journal).unwrap().len(),
            MAX_ROLE_RECEIPT_BYTES + 1
        );
        fs::write(&journal, saved).unwrap();
        fs::write(
            Path::new(&receipt.materialization_path).join(ARTIFACT_FILE),
            b"tampered role",
        )
        .unwrap();
        assert!(verify_materialized_role(&layout, &request).is_err());
        fs::write(&path, b"tampered cache").unwrap();
        let mut retry = NativeArtifactStage::begin(&layout, &digest, bytes).unwrap();
        retry.append(input).await.unwrap();
        assert!(retry.finish().await.unwrap().publish().is_err());
        assert_eq!(fs::read(path).unwrap(), b"tampered cache");
    }

    #[tokio::test]
    async fn staging_rejects_unowned_instance_and_managed_link() {
        let (dir, layout) = fixture();
        let digest = format!("sha256:{}", "a".repeat(64));
        let wrong = InstanceLayout::resolve(
            InstancePlacement::new(layout.root().display().to_string()),
            dir.path(),
        )
        .unwrap();
        assert!(NativeArtifactStage::begin(&wrong, &digest, 1).is_err());
        let target = layout.deployment_cache_entry(&digest).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside"), &target).unwrap();
        assert!(NativeArtifactStage::begin(&layout, &digest, 1).is_err());
        assert!(verified_native_cache_entry(&layout, &digest, 1).is_err());
        assert!(!dir.path().join("outside").exists());
    }
}
