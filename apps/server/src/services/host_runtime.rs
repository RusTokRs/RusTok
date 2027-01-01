use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};
use crate::services::commerce_provider_runtime::attach_commerce_provider_registries;
use crate::services::event_bus::{event_bus_from_context, transactional_event_bus_from_context};
use crate::services::field_definition_cache::{
    SharedFieldDefinitionCache, field_definition_cache_from_context,
};
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_api::HostRuntimeContext;
use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};

/// Immutable provider snapshot shared by every consumer in one host generation.
#[derive(Clone)]
pub struct SharedHostRuntimeContext(pub(crate) HostRuntimeContext);

#[derive(Clone, Default)]
struct HostRuntimeCompositionLock(Arc<Mutex<()>>);

#[derive(Clone)]
struct IndexReplayStopKeepalive {
    _receiver: tokio::sync::watch::Receiver<bool>,
}

/// Compose and publish the host capability snapshot exactly once.
///
/// The extension registry and deployment-selected providers must be finalized
/// before this function runs. GraphQL, module work and native server functions
/// only clone the published snapshot; no consumer may rebuild its identity.
pub fn initialize_host_runtime_context(ctx: &ServerRuntimeContext) -> Result<()> {
    if ctx.settings().runtime.is_registry_only() {
        return Err(Error::BadRequest(
            "Registry-only host does not compose a host capability snapshot".to_string(),
        ));
    }

    let candidate = HostRuntimeCompositionLock::default();
    ctx.shared_insert_if_absent(candidate.clone());
    let lock = ctx
        .shared_get::<HostRuntimeCompositionLock>()
        .unwrap_or(candidate);
    let _guard = lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let stop = crate::services::app_lifecycle::StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started before host capability composition".to_string(),
        ));
    }
    if ctx.shared_contains::<SharedHostRuntimeContext>() {
        return Ok(());
    }

    let registry = ctx.shared_get::<ModuleRegistry>().ok_or_else(|| {
        Error::Message(
            "ModuleRegistry is unavailable; host capability composition requires boot-owned registry state"
                .to_string(),
        )
    })?;
    let extensions = ctx.shared_get::<Arc<ModuleRuntimeExtensions>>().ok_or_else(|| {
        Error::Message(
            "ModuleRuntimeExtensions is unavailable; host capability composition requires finalized extensions"
                .to_string(),
        )
    })?;
    let marketplace_catalog = ctx
        .shared_get::<rustok_modules::SharedModuleMarketplaceCatalog>()
        .ok_or_else(|| {
            Error::Message(
                "SharedModuleMarketplaceCatalog is unavailable; host capability composition requires the boot-owned catalog"
                    .to_string(),
            )
        })?;

    let policy_reader = super::effective_module_policy::ServerEffectiveModulePolicyReader::shared(
        ctx.db_clone(),
        registry.clone(),
    );
    let host = HostRuntimeContext::new(ctx.db_clone())
        .with_shared_value(transactional_event_bus_from_context(ctx))
        .with_shared_value(registry.clone());
    let host = extensions
        .apply_to_host_runtime(host)
        .with_shared_value(extensions.clone())
        .with_shared_value(rustok_api::admin_delegation::AdminDelegation(Arc::new(
            super::rbac_request_scope::HostAdminDelegation::new(ctx.db_clone()),
        )));
    let host =
        if let Some(writer) = ctx.shared_get::<rustok_channel::SalesChannelIndexEventWriter>() {
            host.with_shared_value(writer)
        } else {
            host
        };
    let host = if registry.contains("auth") {
        let read = ctx.shared_get_or_insert_with(|| {
            rustok_auth::in_process_oauth_application_read_port(ctx.db_clone())
        });
        let reference =
            ctx.shared_get_or_insert_with(rustok_auth::in_process_oauth_application_reference_port);
        host.with_shared_value(read).with_shared_value(reference)
    } else {
        host
    };
    let host = if registry.contains("flex")
        || registry.contains("order")
        || registry.contains("forum")
    {
        let read = host.shared_get::<flex_ports::SharedFlexAttachedValuesReadPort<sea_orm::DatabaseConnection>>()
                .unwrap_or_else(|| ctx.shared_get_or_insert_with(|| flex::in_process_attached_values_read_port(host.shared_get::<flex_ports::FlexDonorRegistry>().unwrap_or_default())));
        let transaction = host.shared_get::<flex_ports::SharedFlexAttachedValuesTransactionPort<sea_orm::DatabaseTransaction>>()
                .unwrap_or_else(|| ctx.shared_get_or_insert_with(|| flex::in_process_attached_values_transaction_port(host.shared_get::<flex_ports::FlexDonorRegistry>().unwrap_or_default())));
        host.with_shared_value(read).with_shared_value(transaction)
    } else {
        host
    };
    #[cfg(feature = "mod-forum")]
    let host = if registry.contains("forum") {
        let runtime = host
            .shared_get::<rustok_forum::ForumTopicFlexRuntime>()
            .or_else(|| ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
            .or_else(|| {
                host.shared_get::<flex_ports::SharedFlexAttachedValuesTransactionPort<
                    sea_orm::DatabaseTransaction,
                >>()
                .map(rustok_forum::ForumTopicFlexRuntime::new)
            });
        match runtime {
            Some(runtime) => host.with_shared_value(runtime),
            None => host,
        }
    } else {
        host
    };
    #[cfg(feature = "mod-order")]
    let host = if registry.contains("order") {
        let runtime = host
            .shared_get::<rustok_order::OrderServiceRuntime>()
            .or_else(|| ctx.shared_get::<rustok_order::OrderServiceRuntime>())
            .or_else(|| {
                type Locales = rustok_channel_ports::SharedChannelLocalePolicyTransactionPort<
                    sea_orm::DatabaseTransaction,
                >;
                let locales = host
                    .shared_get::<Option<Locales>>()
                    .or_else(|| ctx.shared_get::<Option<Locales>>())
                    .unwrap_or_else(|| {
                        host.shared_get::<Locales>()
                            .or_else(|| ctx.shared_get::<Locales>())
                    });
                Some(rustok_order::OrderServiceRuntime::new(
                    host.shared_get::<flex_ports::SharedFlexAttachedValuesTransactionPort<
                        sea_orm::DatabaseTransaction,
                    >>(),
                    locales,
                ))
            });
        match runtime {
            Some(runtime) => {
                ctx.shared_insert(runtime.clone());
                host.with_shared_value(runtime)
            }
            None => host,
        }
    } else {
        host
    };
    let host = match ctx
        .shared_get::<Arc<super::event_transport_factory::EventRuntime>>()
        .and_then(|runtime| runtime.outbox_queue_observer(ctx.db()))
    {
        Some(observer) => {
            host.with_shared_value(rustok_api::SharedOutboxTenantDiagnostics(Arc::new(
                super::event_delivery_control_adapter::ServerOutboxTenantDiagnostics(observer),
            )))
        }
        None => host,
    };
    // Native FFA admin adapters reuse the same RBAC role writer and module
    // availability provider as GraphQL; no parallel mutation authority is created.
    let host = if extensions
        .get::<rustok_auth::UserAdminMutationRuntime>()
        .is_some()
    {
        host.with_shared_value(
            crate::graphql::rbac_runtime::rbac_graphql_role_writer_from_context(ctx),
        )
    } else {
        host
    };
    let host = if let Some(availability) =
        crate::services::rbac_module_availability::rbac_module_availability_handle(ctx)
    {
        host.with_shared_value(availability)
    } else {
        host
    };
    let host = attach_commerce_provider_registries(host, ctx)?;
    let host = host.with_shared_value(marketplace_catalog);
    let host = attach_storage_runtime(host, ctx);
    let host = attach_cache_runtime(host, ctx);

    #[cfg(feature = "mod-media")]
    let host = if registry.contains("media") {
        attach_media_admin_provider(host, policy_reader.clone())
    } else {
        host
    };

    #[cfg(all(feature = "mod-forum", feature = "mod-media"))]
    let host = if registry.contains("forum") && registry.contains("media") {
        attach_forum_media_asset_read_provider(host, ctx)
    } else {
        host
    };

    #[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
    let host = attach_category_media_retention(host)?;

    #[cfg(feature = "mod-alloy")]
    let host = if let Some(alloy_runtime) = ctx.shared_get::<alloy::SharedAlloyRuntime>() {
        let storage = ctx.shared_get::<rustok_storage::StorageRuntime>();
        let host =
            host.with_shared_value(alloy::SharedAlloyScriptAssistPort(alloy_runtime.0.clone()));
        let host = host.with_shared_value(alloy_runtime);
        let host = host.with_shared_value(
            crate::services::registry_governance::alloy_release_governance_handle(ctx.db_clone()),
        );
        if let Some(storage) = storage {
            host.with_shared_value(
                crate::services::registry_governance::alloy_published_rhai_source_provider_handle(
                    ctx.db_clone(),
                    storage,
                ),
            )
        } else {
            tracing::warn!(
                "Alloy published-release import requires initialized durable storage; omitting Rhai source provider handle"
            );
            host
        }
    } else {
        host
    };

    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started during host capability composition".to_string(),
        ));
    }

    // Request transports share the uncached owner policy reader from this
    // immutable host composition. Publish it after extension composition so
    // no extension can substitute a competing availability authority.
    let host = host.with_shared_value(policy_reader);
    #[cfg(feature = "mod-product")]
    let host = rustok_product::category_image_admin::attach_product_category_image_admin_port(host);

    #[cfg(feature = "mod-blog")]
    let host = if !registry.contains("blog")
        || host
            .shared_get::<rustok_blog::services::SharedScheduledPublishAdmission>()
            .is_some()
    {
        host
    } else {
        host.with_shared_value(
            super::effective_module_policy::blog_scheduled_publish_admission(
                ctx.db_clone(),
                registry,
            ),
        )
    };
    ctx.shared_insert(SharedHostRuntimeContext(host));
    Ok(())
}

/// Return the immutable host capability snapshot to GraphQL, native server functions and workers.
pub fn host_runtime_context_from_context(ctx: &ServerRuntimeContext) -> Result<HostRuntimeContext> {
    ctx.shared_get::<SharedHostRuntimeContext>()
        .map(|shared| shared.0)
        .ok_or_else(|| {
            Error::Message(
                "SharedHostRuntimeContext is unavailable; host capability composition must complete before runtime consumers start"
                    .to_string(),
            )
        })
}

/// Initialize serving-profile cache services before GraphQL schema publication.
///
/// Worker and registry-only hosts deliberately skip these GraphQL-backed
/// services while retaining their own runtime/provider responsibilities.
pub fn initialize_serving_runtime_services(ctx: &ServerRuntimeContext) -> Result<()> {
    if !ctx.settings().runtime.serves_http() {
        return Ok(());
    }
    let _host_runtime = host_runtime_context_from_context(ctx)?;

    let stop = crate::services::app_lifecycle::StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started before serving runtime services".to_string(),
        ));
    }
    ctx.shared_insert_if_absent(IndexReplayStopKeepalive {
        _receiver: stop.subscribe(),
    });

    #[cfg(feature = "mod-seo")]
    crate::services::seo_redirect_cache_reconciliation::start_seo_redirect_cache_reconciliation(
        ctx,
    );

    let _cache = field_definition_cache_from_context(ctx, event_bus_from_context(ctx));
    if ctx.shared_get::<SharedFieldDefinitionCache>().is_none() {
        return Err(Error::Message(
            "FieldDefinitionCache failed to publish during serving runtime initialization"
                .to_string(),
        ));
    }
    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started during serving runtime service initialization".to_string(),
        ));
    }
    Ok(())
}

fn attach_storage_runtime(
    host: HostRuntimeContext,
    ctx: &ServerRuntimeContext,
) -> HostRuntimeContext {
    if let Some(storage) = ctx.shared_get::<rustok_storage::StorageRuntime>() {
        host.with_shared_value(storage)
    } else {
        host
    }
}

fn attach_cache_runtime(
    host: HostRuntimeContext,
    ctx: &ServerRuntimeContext,
) -> HostRuntimeContext {
    if !ctx.settings().runtime.serves_http() {
        return host;
    }
    let service = crate::services::cache_runtime::ensure_cache_service(ctx);
    let host = host.with_shared_value(service.clone());
    match crate::common::settings::resolve_environment_name() {
        Ok(environment) => {
            let cache = rustok_cache::CacheRuntime {
                service,
                environment,
            };
            host.with_shared_value(cache.public_record_cache())
                .with_shared_value(cache)
        }
        Err(error) => {
            tracing::warn!(%error, "Skipping host cache namespace for module reads");
            host
        }
    }
}

#[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
fn attach_category_media_retention(host: HostRuntimeContext) -> Result<HostRuntimeContext> {
    use rustok_distribution::TaxonomyCategoryMediaRuntime;
    use rustok_media::{MediaAssetPorts, MediaPublicImageProvider};

    // Only the admitted shared extension generation supplies the binding.
    // Do not resolve a second deployment candidate after listener composition.
    let Some(binding) = host.shared_get::<TaxonomyCategoryMediaRuntime>() else {
        return Ok(host);
    };
    let public = host.shared_get::<MediaPublicImageProvider>();
    let assets = host.shared_get::<MediaAssetPorts>();
    match (public, assets) {
        (Some(public), Some(assets)) if binding.matches_selected(&public, &assets) => {
            Ok(host.with_shared_value(binding.retention()))
        }
        _ => Err(Error::Message(
            "Category Media retention binding does not match selected Media authority".into(),
        )),
    }
}

#[cfg(feature = "mod-media")]
fn attach_media_admin_provider(
    host: HostRuntimeContext,
    effective_policy: rustok_api::module_policy::SharedModuleEffectivePolicyReader,
) -> HostRuntimeContext {
    use rustok_media::MediaAdminProvider;

    // Pair a chosen implementation with the host's uncached request authority,
    // not the cached operator projection exposed by the native router.
    let operations = match host.shared_get::<MediaAdminProvider>() {
        Some(selected) => selected.operations,
        None => {
            let Some(storage) = host.shared_get::<rustok_storage::StorageRuntime>() else {
                return host;
            };
            Arc::new(rustok_media::MediaService::new(host.db_clone(), storage))
        }
    };
    host.with_shared_value(MediaAdminProvider {
        operations,
        effective_policy,
    })
}

#[cfg(all(feature = "mod-forum", feature = "mod-media"))]
fn attach_forum_media_asset_read_provider(
    host: HostRuntimeContext,
    ctx: &ServerRuntimeContext,
) -> HostRuntimeContext {
    use rustok_media::{MediaAssetReadPort, MediaService};
    use rustok_storage::StorageRuntime;

    if let Some(ports) = host.shared_get::<rustok_media::MediaAssetPorts>() {
        ctx.shared_insert(ports.clone());
        ctx.shared_insert(ports.read());
        ctx.shared_insert(ports.write());
        return host
            .with_shared_value(ports.read())
            .with_shared_value(ports.write());
    }
    if let Some(provider) = host.shared_get::<Arc<dyn MediaAssetReadPort>>() {
        ctx.shared_insert(provider);
        return host;
    }

    if let Some(ports) = ctx.shared_get::<rustok_media::MediaAssetPorts>() {
        return host
            .with_shared_value(ports.read())
            .with_shared_value(ports.write())
            .with_shared_value(ports);
    }
    if let Some(provider) = ctx.shared_get::<Arc<dyn MediaAssetReadPort>>() {
        return host.with_shared_value(provider);
    }

    let Some(storage) = ctx.shared_get::<StorageRuntime>() else {
        tracing::warn!(
            "Forum attachment reconciliation Media provider is unavailable; host capabilities will fail closed"
        );
        return host;
    };

    let ports =
        rustok_media::MediaAssetPorts::new(Arc::new(MediaService::new(ctx.db_clone(), storage)));
    let provider = ports.read();
    ctx.shared_insert(provider.clone());
    ctx.shared_insert(ports.write());
    ctx.shared_insert(ports.clone());

    host.with_shared_value(ports).with_shared_value(provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::{RuntimeHostMode, RustokSettings};
    use crate::services::app_lifecycle::StopHandle;
    use crate::services::field_definition_cache::{
        FieldDefinitionCacheGenerationReconciliationHandle, FieldDefinitionCacheInvalidationHandle,
    };
    use sea_orm::Database;

    #[tokio::test]
    async fn host_runtime_context_accessor_preserves_shared_provider_identity() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("host runtime test database");
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let provider = std::sync::Arc::new("provider identity".to_string());
        let host = HostRuntimeContext::new(db).with_shared_value(provider.clone());
        ctx.shared_insert(SharedHostRuntimeContext(host));

        let resolved =
            host_runtime_context_from_context(&ctx).expect("published host capability snapshot");
        let selected = resolved
            .shared_get::<std::sync::Arc<String>>()
            .expect("published provider value");

        assert!(std::sync::Arc::ptr_eq(&provider, &selected));
    }

    #[tokio::test]
    async fn serving_runtime_services_require_the_host_snapshot_before_side_effects() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("host runtime test database");
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Api;
        let ctx = ServerRuntimeContext::new(db, settings);

        assert!(initialize_serving_runtime_services(&ctx).is_err());
        assert!(!ctx.shared_contains::<StopHandle>());
        assert!(!ctx.shared_contains::<SharedFieldDefinitionCache>());
        assert!(!ctx.shared_contains::<FieldDefinitionCacheInvalidationHandle>());
        assert!(!ctx.shared_contains::<FieldDefinitionCacheGenerationReconciliationHandle>());
    }

    #[tokio::test]
    async fn non_serving_modes_skip_graphql_runtime_services() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("host runtime test database");

        for mode in [RuntimeHostMode::Worker, RuntimeHostMode::RegistryOnly] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            let ctx = ServerRuntimeContext::new(db.clone(), settings);

            initialize_serving_runtime_services(&ctx)
                .expect("non-serving host must skip GraphQL sidecars");

            assert!(crate::services::graphql_schema::init_graphql_schema(&ctx).is_err());
            assert!(!ctx.shared_contains::<crate::graphql::SharedGraphqlSchema>());
            if mode == RuntimeHostMode::RegistryOnly {
                assert!(initialize_host_runtime_context(&ctx).is_err());
                assert!(!ctx.shared_contains::<HostRuntimeCompositionLock>());
                assert!(!ctx.shared_contains::<SharedHostRuntimeContext>());
            }
            assert!(!ctx.shared_contains::<StopHandle>());
            assert!(!ctx.shared_contains::<SharedFieldDefinitionCache>());
            assert!(!ctx.shared_contains::<FieldDefinitionCacheInvalidationHandle>());
            assert!(!ctx.shared_contains::<FieldDefinitionCacheGenerationReconciliationHandle>());
            #[cfg(feature = "mod-seo")]
            assert!(
                !ctx.shared_contains::<
                    crate::services::seo_redirect_cache_reconciliation::SeoRedirectCacheReconciliationHandle,
                >()
            );
        }
    }

    #[cfg(all(feature = "mod-forum", feature = "mod-media"))]
    #[tokio::test]
    async fn host_selected_media_provider_wins_over_embedded_construction() {
        use rustok_core::ModuleRuntimeExtensions;
        use rustok_media::{MediaAssetReadPort, MediaService};
        use rustok_storage::{LocalStorageConfig, StorageRuntime};
        use std::sync::Arc;

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let storage = StorageRuntime::local(&LocalStorageConfig {
            base_dir: std::env::temp_dir()
                .join(format!(
                    "rustok-host-media-provider-{}",
                    uuid::Uuid::new_v4()
                ))
                .display()
                .to_string(),
            base_url: String::new(),
            fsync: false,
        })
        .expect("local storage should initialize");
        let external: Arc<dyn MediaAssetReadPort> =
            Arc::new(MediaService::new(db.clone(), storage));
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(external.clone());

        let host = extensions.apply_to_host_runtime(HostRuntimeContext::new(db));
        let resolved = attach_forum_media_asset_read_provider(host, &ctx);
        let selected = resolved
            .shared_get::<Arc<dyn MediaAssetReadPort>>()
            .expect("host-published provider should remain selected");
        assert!(Arc::ptr_eq(&external, &selected));
    }

    #[cfg(feature = "mod-translation")]
    #[tokio::test]
    async fn host_context_receives_initialized_storage_runtime() {
        use rustok_storage::{LocalStorageConfig, StorageRuntime};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("host storage test database");
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let storage = StorageRuntime::local(&LocalStorageConfig {
            base_dir: std::env::temp_dir()
                .join(format!("rustok-host-storage-{}", uuid::Uuid::new_v4()))
                .display()
                .to_string(),
            base_url: "/host-artifacts".to_string(),
            fsync: false,
        })
        .expect("local storage should initialize");
        ctx.shared_insert(storage);

        let host = attach_storage_runtime(HostRuntimeContext::new(db), &ctx);
        assert!(host.shared_get::<StorageRuntime>().is_some());
    }
}
