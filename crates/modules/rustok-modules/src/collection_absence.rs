//! Modules-owner collection completion evidence, not a storage CRUD facade.
//! The caller must already hold the exact owner authority for the observation.
//! Absence is an observation, not proof of writer quiescence or physical reclamation.

use object_store::{ObjectMeta, ObjectStoreExt, path::Path};
use rustok_storage::StorageRuntime;

pub(crate) async fn confirm_absence(
    runtime: &StorageRuntime,
    path: &Path,
) -> object_store::Result<()> {
    require_absent(runtime.objects.head(path).await)
}

fn require_absent(observation: object_store::Result<ObjectMeta>) -> object_store::Result<()> {
    match observation {
        Err(object_store::Error::NotFound { .. }) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(object_store::Error::Generic {
            store: "ModulesCollection",
            source: Box::new(std::io::Error::other(
                "object remains visible during absence observation",
            )),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collection_requires_observed_absence_not_delete_acknowledgement() {
        let storage = StorageRuntime::in_memory();
        let path = Path::from("module-artifact/objects/platform/collection-test");
        storage
            .objects
            .put(&path, bytes::Bytes::from_static(b"visible").into())
            .await
            .unwrap();
        assert!(confirm_absence(&storage, &path).await.is_err());
        storage.objects.delete(&path).await.unwrap();
        confirm_absence(&storage, &path).await.unwrap();
    }

    #[test]
    fn probe_error_cannot_complete_collection() {
        let error = object_store::Error::Generic {
            store: "test",
            source: Box::new(std::io::Error::other("injected provider failure")),
        };
        assert!(require_absent(Err(error)).is_err());
    }
}
