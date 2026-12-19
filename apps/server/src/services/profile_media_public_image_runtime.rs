#[cfg(feature = "mod-media")]
use std::sync::Arc;

use rustok_core::ModuleRuntimeExtensions;

use crate::services::server_runtime_context::ServerRuntimeContext;

/// Selects the shared Media public-image provider during extension construction,
/// before any host surface or worker snapshots the registry.
///
/// Selection order is deployment-owned:
/// 1. a provider pre-seeded in `ServerRuntimeContext` (for example an extracted Media adapter);
/// 2. an existing module runtime extension provider;
/// 3. the embedded Media owner service when local storage is available.
///
/// Presentation consumers remain transport-neutral. They receive only
/// `MediaPublicImageProvider` and never inspect gRPC endpoints, storage credentials, or
/// Media public route construction.
pub(super) fn register_profile_media_public_image_provider(
    ctx: &ServerRuntimeContext,
    extensions: &mut ModuleRuntimeExtensions,
) {
    #[cfg(feature = "mod-media")]
    {
        use rustok_media::{
            MediaPublicImageProvider, MediaPublicImageReadPort, MediaPublicImageService,
        };

        if let Some(owned_images) = select_own_ready_image_provider(ctx, extensions) {
            extensions.insert(owned_images.clone());
            ctx.shared_insert(owned_images);
        }

        let selected = ctx
            .shared_get::<MediaPublicImageProvider>()
            .or_else(|| extensions.get::<MediaPublicImageProvider>().cloned())
            .or_else(|| {
                ctx.shared_get::<rustok_storage::StorageRuntime>()
                    .map(|storage| {
                        let provider: Arc<dyn MediaPublicImageReadPort> =
                            Arc::new(MediaPublicImageService::new(ctx.db_clone(), storage));
                        MediaPublicImageProvider::new(provider)
                    })
            });

        if let Some(selected) = selected {
            extensions.insert(selected.clone());
            // Publish the selected port for host consumers, but leave the
            // complete extension registry to its bootstrap owner. Replacing
            // an already published Arc would split the runtime generation.
            ctx.shared_insert(selected);
        }
    }

    #[cfg(not(feature = "mod-media"))]
    {
        let _ = (ctx, extensions);
    }
}

#[cfg(feature = "mod-media")]
fn select_own_ready_image_provider(
    ctx: &ServerRuntimeContext,
    extensions: &ModuleRuntimeExtensions,
) -> Option<rustok_media::MediaOwnReadyImageProvider> {
    use rustok_media::{MediaOwnReadyImageProvider, MediaService};

    ctx.shared_get::<MediaOwnReadyImageProvider>()
        .or_else(|| extensions.get::<MediaOwnReadyImageProvider>().cloned())
        .or_else(|| {
            ctx.shared_get::<rustok_storage::StorageRuntime>()
                .map(|storage| {
                    MediaOwnReadyImageProvider(Arc::new(MediaService::new(ctx.db_clone(), storage)))
                })
        })
}

#[cfg(all(test, feature = "mod-media"))]
mod tests {
    use super::register_profile_media_public_image_provider;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use rustok_core::ModuleRuntimeExtensions;
    use rustok_media::{
        MediaPublicImageProvider, MediaPublicImageReadPort, MediaPublicImageService,
    };
    use rustok_storage::{LocalStorageConfig, StorageRuntime};
    use sea_orm::Database;
    use std::sync::Arc;

    fn local_storage(directory: &tempfile::TempDir) -> StorageRuntime {
        StorageRuntime::local(&LocalStorageConfig {
            base_dir: directory.path().display().to_string(),
            base_url: String::new(),
            fsync: false,
        })
        .expect("local media storage should initialize")
    }

    #[tokio::test]
    async fn deployment_seeded_provider_wins_and_reaches_host_runtime() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let runtime = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let directory = tempfile::tempdir().expect("temporary media directory should exist");
        let storage = local_storage(&directory);
        runtime.shared_insert(storage.clone());

        let extension_port: Arc<dyn MediaPublicImageReadPort> =
            Arc::new(MediaPublicImageService::new(db.clone(), storage.clone()));
        let deployment_port: Arc<dyn MediaPublicImageReadPort> =
            Arc::new(MediaPublicImageService::new(db.clone(), storage));

        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(MediaPublicImageProvider::new(extension_port));
        runtime.shared_insert(MediaPublicImageProvider::new(deployment_port.clone()));

        register_profile_media_public_image_provider(&runtime, &mut extensions);
        let resolved_provider = extensions
            .get::<MediaPublicImageProvider>()
            .expect("selected provider should be published");
        assert!(Arc::ptr_eq(&deployment_port, &resolved_provider.port()));

        let host = extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db));
        let host_provider = host
            .shared_get::<MediaPublicImageProvider>()
            .expect("selected provider should reach server functions");
        assert!(Arc::ptr_eq(&deployment_port, &host_provider.port()));
        assert!(
            !runtime.shared_contains::<Arc<ModuleRuntimeExtensions>>(),
            "provider registration must not publish the incomplete extension registry"
        );
    }

    #[tokio::test]
    async fn embedded_provider_is_registered_when_no_override_exists() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let runtime = ServerRuntimeContext::new(db, RustokSettings::default());
        let directory = tempfile::tempdir().expect("temporary media directory should exist");
        runtime.shared_insert(local_storage(&directory));

        let mut extensions = ModuleRuntimeExtensions::default();
        register_profile_media_public_image_provider(&runtime, &mut extensions);

        assert!(extensions.contains::<MediaPublicImageProvider>());
        assert!(runtime.shared_get::<MediaPublicImageProvider>().is_some());
        let host = extensions
            .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(runtime.db_clone()));
        let graph = extensions
            .get::<rustok_media::MediaOwnReadyImageProvider>()
            .unwrap();
        let native = host
            .shared_get::<rustok_media::MediaOwnReadyImageProvider>()
            .unwrap();
        assert!(Arc::ptr_eq(&graph.0, &native.0));
    }
}
