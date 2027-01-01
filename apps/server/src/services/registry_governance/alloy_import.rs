use async_trait::async_trait;
use rustok_modules::{ArtifactReleaseRef, ModuleControlPlane, ModuleGovernanceErrorCategory};
use rustok_storage::StorageRuntime;
use sea_orm::DatabaseConnection;

/// Server composition adapter for one exact published Rhai release. Registry
/// metadata and workspace bytes are resolved through the module owner; this
/// adapter cannot read catalog DTOs, upload objects, or mutable OCI tags.
#[derive(Clone)]
pub(crate) struct ServerAlloyPublishedRhaiSourceProvider {
    db: DatabaseConnection,
    storage: StorageRuntime,
}

impl ServerAlloyPublishedRhaiSourceProvider {
    pub(crate) fn new(db: DatabaseConnection, storage: StorageRuntime) -> Self {
        Self { db, storage }
    }
}

#[async_trait]
impl alloy::AlloyPublishedRhaiSourceProvider for ServerAlloyPublishedRhaiSourceProvider {
    async fn load_published_rhai_source(
        &self,
        release: &ArtifactReleaseRef,
    ) -> Result<alloy::AlloyPublishedRhaiSource, alloy::AlloyImportError> {
        let control_plane = ModuleControlPlane::new(self.db.clone());
        let blobs = control_plane.artifact_blob_store(self.storage.clone());
        let source = control_plane
            .publication()
            .published_rhai_workspace(release, &blobs)
            .await
            .map_err(|error| match error.category() {
                ModuleGovernanceErrorCategory::NotFound => {
                    alloy::AlloyImportError::SourceUnavailable(
                        "the canonical published Rhai workspace is unavailable".to_string(),
                    )
                }
                ModuleGovernanceErrorCategory::InvalidInput
                | ModuleGovernanceErrorCategory::PermissionDenied
                | ModuleGovernanceErrorCategory::Conflict => {
                    alloy::AlloyImportError::IneligibleRelease
                }
                ModuleGovernanceErrorCategory::Internal => alloy::AlloyImportError::Storage(
                    "published Rhai workspace resolution failed".to_string(),
                ),
            })?;
        Ok(alloy::AlloyPublishedRhaiSource {
            release: source.release,
            workspace: source.workspace,
        })
    }
}
