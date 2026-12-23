use std::sync::Arc;

use crate::error::{Error, Result};
use rustok_core::{ModuleRegistry, events::TransactionalEventBus};

use crate::auth::AuthConfig;
use crate::common::settings::{RuntimeHostMode, RustokSettings, SharedRustokSettings};
use crate::graphql::AppSchema;
use crate::middleware;
use crate::middleware::rate_limit::{
    PUBLIC_READINESS_RATE_LIMIT_PREFIXES, PathRateLimitMiddlewareState, PathRateLimitPolicy,
    RateLimitCleanupTaskRegistry, RateLimitConfig, RateLimitNamespace, RateLimitPaths, RateLimiter,
    cleanup_task,
};
use crate::modules;
use crate::modules::{DeploymentSurfaceContract, ManifestManager};
#[cfg(feature = "mod-workflow")]
use crate::services::app_lifecycle::WorkflowCronSchedulerRequirement;
use crate::services::cache_runtime::ensure_cache_service;
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::event_transport_factory::{build_event_runtime, registry_event_transport};
use crate::services::graphql_schema::init_graphql_schema;
use crate::services::host_runtime::{
    initialize_host_runtime_context, initialize_serving_runtime_services,
};
use crate::services::marketplace_catalog::{
    LocalManifestMarketplaceProvider, MarketplaceCatalogProvider, MarketplaceCatalogService,
    SharedMarketplaceCatalogService,
};
use crate::services::marketplace_catalog_cache::HardenedRegistryMarketplaceProvider;
use crate::services::module_event_dispatcher::{
    materialize_prepared_runtime_extensions_with_host_providers, prepare_module_runtime_extensions,
    spawn_module_event_dispatcher,
};
use crate::services::oauth_app::sync_manifest_managed_apps_for_all_tenants;
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::product_catalog_deployment::configure_product_catalog_deployment;
use crate::services::profile_media_public_image_deployment::configure_profile_media_public_image_deployment;
use crate::services::server_runtime_context::{ServerRuntimeContext, published_worker_running};
use rustok_cache::CacheService;
use rustok_core::ModuleRuntimeExtensions;

pub struct AppRuntimeBootstrap {
    pub deployment_surfaces: DeploymentSurfaceContract,
    pub registry: ModuleRegistry,
    // Non-serving hosts do not compose a GraphQL runtime.
    pub graphql_schema: Option<Arc<AppSchema>>,
    pub rate_limit_state: PathRateLimitMiddlewareState,
}

fn validate_compiled_surface_contract(
    contract: &DeploymentSurfaceContract,
    compiled_embed_admin: bool,
    compiled_embed_storefront: bool,
) -> Result<()> {
    if contract.embed_admin && !compiled_embed_admin {
        return Err(Error::BadRequest(
            "modules.toml requires embedded admin, but the server was built without feature `embed-admin`".to_string(),
        ));
    }

    if contract.embed_storefront && !compiled_embed_storefront {
        return Err(Error::BadRequest(
            "modules.toml requires embedded storefront, but the server was built without feature `embed-storefront`".to_string(),
        ));
    }

    Ok(())
}

/// Standalone application bootstrap also owns the outer lifecycle gate.
/// Router bootstrap invokes the inner operation under its own phase claim.
pub async fn bootstrap_app_runtime(
    runtime_ctx: ServerRuntimeContext,
    auth_config: AuthConfig,
) -> Result<AppRuntimeBootstrap> {
    use crate::services::app_lifecycle::ServerBootstrapInitializationLock;
    use crate::services::server_bootstrap::{BootstrapAttempt, BootstrapPhase};
    use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

    let stop = StopHandle::ensure(&runtime_ctx);
    let initialization = ServerBootstrapInitializationLock::ensure(&runtime_ctx);
    let Some(_guard) = await_worker_startup_or_stop(&stop, initialization.lock()).await else {
        return Err(Error::Message(
            "server shutdown started before application runtime bootstrap".to_string(),
        ));
    };
    let attempt = BootstrapAttempt::begin(&runtime_ctx, BootstrapPhase::Runtime)?;
    let runtime = bootstrap_app_runtime_inner(runtime_ctx, auth_config).await?;
    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started during application runtime bootstrap".to_string(),
        ));
    }
    attempt.complete();
    Ok(runtime)
}

pub(super) async fn bootstrap_app_runtime_inner(
    runtime_ctx: ServerRuntimeContext,
    auth_config: AuthConfig,
) -> Result<AppRuntimeBootstrap> {
    use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

    let stop = StopHandle::ensure(&runtime_ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started before application runtime bootstrap".to_string(),
        ));
    }
    let settings = runtime_ctx.settings().clone();
    let manifest = if settings.runtime.is_registry_only() {
        ManifestManager::load().map_err(|error| {
            Error::BadRequest(format!("modules.toml validation failed: {error}"))
        })?
    } else {
        let Some(manifest_result) = await_worker_startup_or_stop(
            &stop,
            PlatformCompositionService::active_manifest(runtime_ctx.db()),
        )
        .await
        else {
            return Err(Error::Message(
                "server shutdown started while loading the active module manifest".to_string(),
            ));
        };
        manifest_result.map_err(|error| {
            Error::BadRequest(format!("platform composition validation failed: {error}"))
        })?
    };
    let deployment_surfaces = match settings.runtime.host_mode {
        RuntimeHostMode::RegistryOnly | RuntimeHostMode::Worker | RuntimeHostMode::Api => {
            DeploymentSurfaceContract {
                profile: rustok_build::DeploymentProfile::HeadlessApi,
                embed_admin: false,
                embed_storefront: false,
            }
        }
        RuntimeHostMode::AdminSsr => DeploymentSurfaceContract {
            profile: rustok_build::DeploymentProfile::ServerWithAdmin,
            embed_admin: true,
            embed_storefront: false,
        },
        RuntimeHostMode::StorefrontSsr => DeploymentSurfaceContract {
            profile: rustok_build::DeploymentProfile::ServerWithStorefront,
            embed_admin: false,
            embed_storefront: true,
        },
        RuntimeHostMode::Full => ManifestManager::deployment_surface_contract(&manifest),
    };
    validate_compiled_surface_contract(
        &deployment_surfaces,
        cfg!(feature = "embed-admin"),
        cfg!(feature = "embed-storefront"),
    )?;

    // Validate the complete manifest before publishing service identities or
    // opening the storage backend. A rejected manifest is not a partial runtime.
    let registry = modules::build_registry();
    ManifestManager::validate(&manifest)
        .and_then(|_| ManifestManager::validate_with_registry(&manifest, &registry))
        .map_err(|error| Error::BadRequest(format!("modules.toml validation failed: {error}")))?;
    // Resolve pure owner declarations once before any external providers,
    // storage, or durable Events routes are opened. Later materialization
    // consumes this exact selection and captures the admitted Events writer.
    let prepared_runtime_extensions = prepare_module_runtime_extensions(&registry)?;
    // Publish the validated selection before Events opens durable broker
    // routes. Explicit worker configuration must be checked against these
    // owners before any external subscription or retention registration.
    runtime_ctx.shared_insert(registry.clone());
    runtime_ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs(
        manifest.modules.keys().cloned(),
    ));
    // Both public application entrypoints must honor the same deployment
    // selections before any provider-dependent host snapshot is constructed.
    let Some(product_catalog_result) =
        await_worker_startup_or_stop(&stop, configure_product_catalog_deployment(&runtime_ctx))
            .await
    else {
        return Err(Error::Message(
            "server shutdown started during product catalog deployment bootstrap".to_string(),
        ));
    };
    product_catalog_result?;

    let Some(profile_media_result) = await_worker_startup_or_stop(
        &stop,
        configure_profile_media_public_image_deployment(&runtime_ctx),
    )
    .await
    else {
        return Err(Error::Message(
            "server shutdown started during profile media deployment bootstrap".to_string(),
        ));
    };
    profile_media_result?;

    let cache_service = ensure_cache_service(&runtime_ctx);
    runtime_ctx.shared_insert(SharedRustokSettings(runtime_ctx.settings_arc()));
    init_marketplace_catalog(&runtime_ctx)?;

    let provision_superadmin =
        super::server_bootstrap::should_initialize_default_superadmin_for_mode(
            settings.runtime.host_mode,
        );
    let event_transport = if settings.runtime.is_registry_only() {
        let Some(transport) =
            await_worker_startup_or_stop(&stop, registry_event_transport(&runtime_ctx)).await
        else {
            return Err(Error::Message(
                "server shutdown started while resolving the registry Events writer".to_string(),
            ));
        };
        let transport = transport?;
        runtime_ctx.shared_insert(transport.clone());
        transport
    } else {
        let Some(storage_result) =
            await_worker_startup_or_stop(&stop, init_storage(&runtime_ctx)).await
        else {
            return Err(Error::Message(
                "server shutdown started while initializing storage".to_string(),
            ));
        };
        storage_result?;

        // Providers capture their publisher during host materialization.
        // Resolve the delivery runtime first so those providers use
        // the same writer as GraphQL, REST, and the background forwarder.
        let events = build_event_runtime(&runtime_ctx).await?;
        if provision_superadmin {
            super::app_lifecycle::admit_iggy_journal_for_bootstrap(&runtime_ctx, &events, &stop)
                .await?;
        }
        events.transport
    };
    runtime_ctx.shared_insert(TransactionalEventBus::new(event_transport));

    if stop.is_stopping() {
        return Err(Error::Message(
            "server shutdown started before default SuperAdmin initialization".to_string(),
        ));
    }
    if provision_superadmin {
        crate::initializers::superadmin::ensure_default_superadmin(&runtime_ctx, &auth_config)
            .await?;
    }

    if settings.events.sales_channel_index_refresh_enabled && !settings.runtime.is_registry_only() {
        if runtime_ctx.db().get_database_backend() != sea_orm::DbBackend::Postgres
            || !registry.contains("channel")
            || !registry.contains("index")
        {
            return Err(Error::Message(
                "SalesChannel Index refresh requires PostgreSQL and selected Channel and Index modules".into(),
            ));
        }
        let writer = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                Error::Message("SalesChannel Index refresh requires the Events writer".into())
            })?;
        runtime_ctx.shared_insert(rustok_channel::SalesChannelIndexEventWriter(writer));
    }
    let runtime_extensions = materialize_prepared_runtime_extensions_with_host_providers(
        prepared_runtime_extensions,
        &settings,
        runtime_ctx.clone(),
        auth_config.clone(),
    )?;
    let Some(product_search_pilot) = await_worker_startup_or_stop(
        &stop,
        super::search_product_catalog_pilot::prepare(&runtime_extensions),
    )
    .await
    else {
        return Err(Error::Message(
            "server shutdown started during Product Search pilot preparation".into(),
        ));
    };
    product_search_pilot?;
    runtime_ctx.shared_insert(runtime_extensions.clone());
    runtime_ctx.shared_insert(rustok_modules::SharedModuleMarketplaceCatalog(Arc::new(
        crate::services::marketplace_catalog_adapter::ServerMarketplaceCatalog::new(
            runtime_ctx.clone(),
            registry.clone(),
        ),
    )));
    if !settings.runtime.is_registry_only() {
        spawn_module_event_dispatcher(&runtime_ctx, &registry, runtime_extensions.clone())?;
        runtime_ctx.shared_insert(crate::services::build_control::ServerBuildControl::shared(
            runtime_ctx.clone(),
        ));
        sync_manifest_managed_apps_for_all_tenants(runtime_ctx.db(), &manifest)
            .await
            .map_err(|error| {
                Error::Message(format!(
                    "Failed to sync manifest-managed OAuth apps: {error}"
                ))
            })?;
        if stop.is_stopping() {
            return Err(Error::Message(
                "server shutdown started during manifest-managed app synchronization".to_string(),
            ));
        }
        let Some(tenant_cache_result) = await_worker_startup_or_stop(
            &stop,
            middleware::tenant::init_tenant_cache_infrastructure(&runtime_ctx, &cache_service),
        )
        .await
        else {
            return Err(Error::Message(
                "server shutdown started while initializing tenant cache infrastructure"
                    .to_string(),
            ));
        };
        tenant_cache_result?;
        #[cfg(all(
            feature = "mod-content",
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-comments"
        ))]
        runtime_ctx.shared_insert(
            rustok_content_orchestration::build_content_orchestration_service(
                runtime_ctx.db_clone(),
                transactional_event_bus_from_context(&runtime_ctx),
            ),
        );
        #[cfg(all(
            feature = "mod-content",
            any(feature = "mod-blog", feature = "mod-forum")
        ))]
        runtime_ctx.shared_insert(rustok_content::SharedCanonicalRouteResolver(
            std::sync::Arc::new(
                rustok_content_orchestration::OwnerCanonicalRouteResolver::new(
                    runtime_ctx.db_clone(),
                ),
            ),
        ));

        #[cfg(feature = "mod-workflow")]
        {
            let workflow_module_installed = manifest.modules.contains_key("workflow");
            let workflow_cron_required =
                workflow_cron_enabled(&settings, workflow_module_installed);
            runtime_ctx.shared_insert(WorkflowCronSchedulerRequirement(workflow_cron_required));

            if workflow_cron_required {
                init_workflow_runtime(&runtime_ctx).await?;
            } else {
                tracing::info!(
                    host_mode = ?settings.runtime.host_mode,
                    configured = settings.runtime.background_workers.workflow_cron_enabled,
                    module_installed = workflow_module_installed,
                    "Workflow cron scheduler disabled for the current runtime profile or module composition"
                );
            }
        }

        let Some(alloy_result) =
            await_worker_startup_or_stop(&stop, init_alloy_runtime(&runtime_ctx, &manifest)).await
        else {
            return Err(Error::Message(
                "server shutdown started while initializing the Alloy runtime".to_string(),
            ));
        };
        alloy_result?;
    }

    if !settings.runtime.is_registry_only() {
        // Publish the finalized host capability snapshot before either
        // module-work registration or GraphQL can capture its providers.
        initialize_host_runtime_context(&runtime_ctx)?;
    }

    initialize_module_work_runtime(&runtime_ctx, &registry, runtime_extensions.as_ref()).await?;

    // GraphQL module policies consume shared runtime capabilities during schema construction.
    // Initialize rate-limit runtimes first so Blog/Search GraphQL policies receive their
    // configured limiter instead of permanently composing a fail-open None handle.
    let rate_limits =
        init_rate_limit_layers(&runtime_ctx, &settings, &cache_service, Some(auth_config))?;
    let graphql_schema = if settings.runtime.serves_http() {
        initialize_serving_runtime_services(&runtime_ctx)?;
        // Use the same validated surfaces that the router mounts, not a
        // subsequent read of a potentially newer composition manifest.
        runtime_ctx.shared_insert(deployment_surfaces.clone());
        Some(init_graphql_schema(&runtime_ctx)?)
    } else {
        None
    };
    if crate::services::app_lifecycle::StopHandle::ensure(&runtime_ctx).is_stopping() {
        return Err(Error::Message(
            "server shutdown started during application runtime bootstrap".to_string(),
        ));
    }

    Ok(AppRuntimeBootstrap {
        deployment_surfaces,
        registry,
        graphql_schema,
        rate_limit_state: rate_limits.combined_state,
    })
}

async fn initialize_module_work_runtime(
    ctx: &ServerRuntimeContext,
    _registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
) -> Result<()> {
    use crate::services::app_lifecycle::{
        ModuleWorkSchedulerHandle, ModuleWorkSchedulerInitializationLock,
        ModuleWorkSchedulerRequirement,
    };
    use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

    let stop = StopHandle::ensure(ctx);
    let registrations = extensions.get::<rustok_runtime::ModuleWorkRegistrations>();
    #[cfg(feature = "mod-pricing")]
    let pricing_sweep_tenants = if ctx.settings().runtime.runs_background_workers() {
        crate::services::pricing_index_sweep::configured_tenants()?
    } else {
        Vec::new()
    };
    #[cfg(feature = "mod-pricing")]
    let pricing_sweep_selected = !pricing_sweep_tenants.is_empty();
    #[cfg(not(feature = "mod-pricing"))]
    let pricing_sweep_selected = false;
    let requirement = ModuleWorkSchedulerRequirement(
        registrations.is_some_and(|registrations| !registrations.is_empty())
            || pricing_sweep_selected,
    );

    // Registration can await, so a check-then-spawn permits competing bootstraps
    // to leave an untracked scheduler running. Cancellation releases this guard.
    let initialization = ModuleWorkSchedulerInitializationLock::ensure(ctx);
    let Some(_guard) = await_worker_startup_or_stop(&stop, initialization.0.lock()).await else {
        if ctx.shared_contains::<ModuleWorkSchedulerHandle>() {
            published_worker_running::<ModuleWorkSchedulerHandle>(
                ctx,
                "Module work scheduler",
                ModuleWorkSchedulerHandle::is_finished,
            )?;
        }
        // Preserve an already published composition decision. A stopped caller
        // must not replace the active initializer's readiness requirement.
        ctx.shared_insert_if_absent(requirement);
        return Ok(());
    };
    // A retained handle must pass the liveness/stop guard. With no handle,
    // continue to the requirement snapshot and the explicit stopped-host
    // no-op below rather than treating terminal shutdown as a startup failure.
    if ctx.shared_contains::<crate::services::app_lifecycle::ModuleWorkSchedulerHandle>()
        && published_worker_running::<crate::services::app_lifecycle::ModuleWorkSchedulerHandle>(
            ctx,
            "Module work scheduler",
            crate::services::app_lifecycle::ModuleWorkSchedulerHandle::is_finished,
        )?
    {
        return Ok(());
    }

    // Record the same registration decision used to start the scheduler so
    // readiness distinguishes an empty composition from a missing task.
    ctx.shared_insert(requirement);
    if !requirement.0 || !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    if stop.is_stopping() {
        tracing::info!("Shutdown requested; skipping module work scheduler startup");
        return Ok(());
    }

    let host = crate::services::host_runtime::host_runtime_context_from_context(ctx)?;
    let artifact_delivery_tenants: rustok_modules::SharedArtifactDeliveryTenantSource = Arc::new(
        crate::services::artifact_delivery_tenants::ServerArtifactDeliveryTenantSource::new(
            ctx.db_clone(),
        ),
    );
    let host = host.with_shared_value(artifact_delivery_tenants);
    let host = if ctx.shared_get::<rustok_storage::StorageRuntime>().is_some() {
        let executor = if let Some(executor) =
            ctx.shared_get::<rustok_modules::SharedArtifactBindingExecutor>()
        {
            executor
        } else {
            let Some(executor_result) = await_worker_startup_or_stop(
                &stop,
                crate::services::artifact_runtime::compose_artifact_binding_executor(ctx),
            )
            .await
            else {
                tracing::info!("Shutdown requested while preparing the artifact binding executor");
                return Ok(());
            };
            executor_result?
        };
        ctx.shared_insert(executor.clone());
        host.with_shared_value(executor)
    } else {
        host
    };
    let scheduler = rustok_runtime::ModuleWorkScheduler::new();
    // Registration only builds an unpublished in-memory scheduler. If shutdown
    // wins, drop that preparation future and release the startup lock instead
    // of making shutdown wait for an unbounded module callback.
    let registration = async {
        if let Some(registrations) = registrations {
            registrations
                .register_all(&host, &scheduler)
                .await
                .map_err(|error| {
                    Error::Message(format!("module work registration failed: {error}"))
                })?;
        }
        #[cfg(feature = "mod-pricing")]
        if pricing_sweep_selected {
            crate::services::pricing_index_sweep::register(
                &host,
                _registry,
                &scheduler,
                pricing_sweep_tenants,
            )
            .await?;
        }
        Ok::<_, Error>(())
    };
    let Some(registration_result) = await_worker_startup_or_stop(&stop, registration).await else {
        tracing::info!("Shutdown requested during module work registration; skipping startup");
        return Ok(());
    };
    registration_result?;
    // Registration can overlap shutdown. Do not create a new scheduler after
    // it completes if shutdown has already been requested.
    if stop.is_stopping() {
        tracing::info!("Shutdown requested during module work registration; skipping startup");
        return Ok(());
    }
    let stop = stop.subscribe();
    let handle = tokio::spawn(async move {
        scheduler
            .run_until_stopped(stop, std::time::Duration::from_secs(1))
            .await;
    });
    ctx.shared_insert(crate::services::app_lifecycle::ModuleWorkSchedulerHandle::new(handle));
    Ok(())
}

pub use crate::services::server_runtime_context::module_runtime_extensions_from_ctx;

async fn init_storage(ctx: &ServerRuntimeContext) -> Result<()> {
    use rustok_storage::StorageRuntime;

    let settings = ctx.settings();
    let mut storage = settings.storage.clone();
    let layout = rustok_runtime::resolve_instance_layout_from_environment()
        .map_err(|error| Error::Message(error.to_string()))?;
    storage.bind_local_base_dir(layout.storage());
    let service = StorageRuntime::from_config(&storage)
        .await
        .map_err(|error| {
            Error::Message(format!("Failed to initialize storage backend: {error}"))
        })?;
    tracing::info!(driver = ?storage.driver, "Initialized storage backend");
    ctx.shared_insert(service);
    Ok(())
}

fn init_marketplace_catalog(ctx: &ServerRuntimeContext) -> Result<()> {
    let mut providers: Vec<Arc<dyn MarketplaceCatalogProvider>> =
        vec![Arc::new(LocalManifestMarketplaceProvider)];
    providers.extend(
        HardenedRegistryMarketplaceProvider::from_env()?
            .into_iter()
            .map(|provider| Arc::new(provider) as Arc<dyn MarketplaceCatalogProvider>),
    );
    let marketplace_catalog = Arc::new(MarketplaceCatalogService::new(providers));
    tracing::info!(
        providers = ?marketplace_catalog.provider_keys(),
        "Initialized bounded marketplace catalog provider chain"
    );
    ctx.shared_insert(SharedMarketplaceCatalogService(marketplace_catalog));
    Ok(())
}

async fn init_alloy_runtime(
    ctx: &ServerRuntimeContext,
    manifest: &crate::modules::ModulesManifest,
) -> Result<()> {
    #[cfg(not(feature = "mod-alloy"))]
    {
        let _ = (ctx, manifest);
        Ok(())
    }

    #[cfg(feature = "mod-alloy")]
    {
        if !manifest.modules.contains_key("alloy") {
            return Ok(());
        }
        if ctx.shared_get::<alloy::SharedAlloyRuntime>().is_none() {
            match crate::common::settings::read_optional_environment_value(
                "RUSTOK_SANDBOX_WORKER_ENDPOINT",
            )
            .map_err(|error| Error::Message(error.to_string()))?
            {
                Some(endpoint) if !endpoint.trim().is_empty() => {
                    let rhai =
                        crate::services::artifact_runtime::sandbox_rhai_executor(ctx).await?;
                    let mut executors = rustok_sandbox::ExecutorRegistry::new();
                    executors.register_isolated_worker(rhai).map_err(|error| {
                        Error::Message(format!("Alloy isolated Rhai executor failed: {error}"))
                    })?;
                    let sandbox = rustok_sandbox::SandboxRuntime::new(
                        executors,
                        Arc::new(rustok_sandbox::CapabilityBrokerRouter::new()),
                    );
                    let draft_runtime = alloy::AlloyDraftRuntime::new(
                        sandbox,
                        rustok_sandbox::SandboxPolicy::default(),
                    )
                    .with_imported_draft_policy_provider(
                        crate::services::registry_governance::alloy_imported_draft_policy_provider_handle(
                            ctx.db_clone(),
                        ),
                    );
                    ctx.shared_insert(alloy::SharedAlloyRuntime(alloy::build_alloy_runtime(
                        ctx.db_clone(),
                        draft_runtime,
                    )));
                }
                Some(_) => {
                    return Err(Error::Message(
                        "RUSTOK_SANDBOX_WORKER_ENDPOINT must not be empty".to_string(),
                    ));
                }
                None => {
                    tracing::warn!(
                        "RUSTOK_SANDBOX_WORKER_ENDPOINT is not configured; Alloy scripting runtime disabled"
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(feature = "mod-workflow")]
fn workflow_cron_enabled(settings: &RustokSettings, workflow_module_installed: bool) -> bool {
    workflow_module_installed
        && settings.runtime.runs_background_workers()
        && settings.runtime.background_workers.workflow_cron_enabled
}

#[cfg(feature = "mod-workflow")]
async fn init_workflow_runtime(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::app_lifecycle::{
        WorkflowCronSchedulerHandle, WorkflowCronSchedulerInitializationLock,
    };
    use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};
    use rustok_workflow::WorkflowCronScheduler;

    // Serialize startup with concurrent bootstraps and shutdown's handle drain.
    let stop = StopHandle::ensure(ctx);
    let initialization = WorkflowCronSchedulerInitializationLock::ensure(ctx);
    let Some(_guard) = await_worker_startup_or_stop(&stop, initialization.0.lock()).await else {
        // Preserve the retained-task error contract even if shutdown won the
        // mutex wait. Do not take the published handle away from the drain.
        if ctx.shared_contains::<WorkflowCronSchedulerHandle>() {
            published_worker_running::<WorkflowCronSchedulerHandle>(
                ctx,
                "Workflow cron scheduler",
                WorkflowCronSchedulerHandle::is_finished,
            )?;
        }
        return Ok(());
    };
    // As with module work, distinguish a retained task from an already
    // drained scheduler. Only the former can be reported as running.
    if ctx.shared_contains::<WorkflowCronSchedulerHandle>()
        && published_worker_running::<WorkflowCronSchedulerHandle>(
            ctx,
            "Workflow cron scheduler",
            WorkflowCronSchedulerHandle::is_finished,
        )?
    {
        return Ok(());
    }

    // A receiver subscribed after send_replace(true) will not observe the old
    // change through changed(); inspect the current value before starting work.
    let stop_rx = stop.subscribe();
    if *stop_rx.borrow() {
        tracing::info!("Shutdown requested; skipping workflow cron scheduler startup");
        return Ok(());
    }

    // The Workflow owner supervises each cron execution in a JoinSet and
    // drains accepted tasks before its scheduler JoinHandle completes. The
    // host's existing bounded shutdown may still force-abort a stalled task.
    let mut scheduler = WorkflowCronScheduler::with_event_bus(
        ctx.db_clone(),
        Some(crate::services::event_bus::transactional_event_bus_from_context(ctx)),
    );
    if let Some(extensions) = ctx.shared_get::<std::sync::Arc<ModuleRuntimeExtensions>>() {
        scheduler = scheduler.with_extensions(&extensions);
    }
    let Some(validation) =
        await_worker_startup_or_stop(&stop, scheduler.validate_persistence()).await
    else {
        return Ok(());
    };
    validation.map_err(|error| {
        Error::Message(format!(
            "Workflow cron durable storage is not initialized: {error}"
        ))
    })?;
    // Schema validation may await migrations during a concurrent shutdown.
    // Recheck the stop signal before publishing the scheduler task handle.
    if *stop_rx.borrow() {
        return Ok(());
    }
    let join_handle = scheduler.start_with_stop(stop_rx);
    ctx.shared_insert(WorkflowCronSchedulerHandle::new(join_handle));
    tracing::info!("Workflow runtime initialized (cron scheduler)");
    Ok(())
}

struct RateLimitLayers {
    combined_state: PathRateLimitMiddlewareState,
}

#[cfg(feature = "embed-admin")]
const ADMIN_PASSWORD_SERVER_FN_PATH: Option<&str> =
    Some(rustok_admin::CHANGE_PASSWORD_SERVER_FN_PATH);
#[cfg(not(feature = "embed-admin"))]
const ADMIN_PASSWORD_SERVER_FN_PATH: Option<&str> = None;

/// Classify only server functions registered in the Leptos inventory. New
/// credential functions belong under `/api/fn/auth/`; keep the general GraphQL
/// relay, current-user read and existing admin password URL unchanged.
fn registered_auth_rate_limit_paths(
    native_routes: impl IntoIterator<Item = (&'static str, axum::http::Method)>,
    admin_password_path: Option<&str>,
) -> RateLimitPaths {
    use crate::controllers::{auth::credential_route_paths, graphql::GRAPHQL_WS_PATH};

    let native_paths = native_routes
        .into_iter()
        .filter_map(|(path, method)| {
            (method == axum::http::Method::POST
                && (Some(path) == admin_password_path
                    || (path.starts_with("/api/fn/auth/")
                        && !matches!(path, "/api/fn/auth/current-user" | "/api/fn/auth/graphql"))))
            .then_some(path)
        })
        .collect();
    RateLimitPaths::Registered {
        http_routes: credential_route_paths()
            .chain(std::iter::once(GRAPHQL_WS_PATH))
            .collect(),
        native_paths,
    }
}

#[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
fn registered_leptos_routes() -> impl IntoIterator<Item = (&'static str, axum::http::Method)> {
    leptos::server_fn::axum::server_fn_paths()
}

#[cfg(not(any(feature = "embed-admin", feature = "embed-storefront")))]
fn registered_leptos_routes() -> impl IntoIterator<Item = (&'static str, axum::http::Method)> {
    std::iter::empty()
}

const OAUTH_RATE_LIMIT_PREFIXES: &[&str] = &[
    "/api/oauth/token",
    "/api/oauth/revoke",
    "/api/oauth/authorize",
    "/api/oauth/consent",
    "/api/oauth/browser-session",
];

fn init_rate_limit_layers(
    ctx: &ServerRuntimeContext,
    settings: &RustokSettings,
    cache_service: &CacheService,
    auth_config: Option<AuthConfig>,
) -> Result<RateLimitLayers> {
    let trusted_auth_dimensions = settings.rate_limit.trusted_auth_dimensions;

    let api_limiter = build_namespaced_rate_limiter(
        ctx,
        settings,
        cache_service,
        settings.rate_limit.requests_per_minute,
        settings.rate_limit.burst,
        RateLimitNamespace::Api,
    )?;
    let auth_limiter = build_namespaced_rate_limiter(
        ctx,
        settings,
        cache_service,
        settings.rate_limit.auth_requests_per_minute,
        settings.rate_limit.auth_burst,
        RateLimitNamespace::Auth,
    )?;
    let oauth_limiter = build_namespaced_rate_limiter(
        ctx,
        settings,
        cache_service,
        settings.rate_limit.oauth_requests_per_minute,
        settings.rate_limit.oauth_burst,
        RateLimitNamespace::Oauth,
    )?;
    let _search_limiter = build_namespaced_rate_limiter(
        ctx,
        settings,
        cache_service,
        settings.rate_limit.requests_per_minute,
        settings.rate_limit.burst,
        RateLimitNamespace::Search,
    )?;

    Ok(RateLimitLayers {
        combined_state: PathRateLimitMiddlewareState {
            policies: Arc::new(vec![
                PathRateLimitPolicy {
                    limiter: oauth_limiter,
                    paths: RateLimitPaths::Prefixes(OAUTH_RATE_LIMIT_PREFIXES.to_vec()),
                },
                PathRateLimitPolicy {
                    limiter: auth_limiter,
                    paths: registered_auth_rate_limit_paths(
                        registered_leptos_routes(),
                        ADMIN_PASSWORD_SERVER_FN_PATH,
                    ),
                },
                PathRateLimitPolicy {
                    limiter: api_limiter.clone(),
                    paths: RateLimitPaths::Prefixes(PUBLIC_READINESS_RATE_LIMIT_PREFIXES.to_vec()),
                },
                PathRateLimitPolicy {
                    limiter: api_limiter,
                    paths: RateLimitPaths::Prefixes(vec!["/api/"]),
                },
            ]),
            auth_config,
            trusted_auth_dimensions,
            request_trust: settings.runtime.request_trust.clone(),
        },
    })
}

fn build_namespaced_rate_limiter(
    ctx: &ServerRuntimeContext,
    settings: &RustokSettings,
    cache_service: &CacheService,
    requests_per_minute: u32,
    burst: u32,
    namespace: RateLimitNamespace,
) -> Result<Arc<RateLimiter>> {
    let stop = crate::services::app_lifecycle::StopHandle::ensure(ctx);
    let registry = ctx.shared_get_or_insert_with(RateLimitCleanupTaskRegistry::default);

    registry.with_open(|tasks| {
        if stop.is_stopping() {
            return Err(Error::Message(
                "server shutdown started before rate-limit initialization".to_string(),
            ));
        }

        // Settings are immutable for one ServerRuntimeContext. Repeated or
        // concurrent bootstrap must reuse its existing limiter/counters and
        // the same Arc consumed by middleware, GraphQL and readiness.
        if let Some(existing) = namespace.resolve(ctx) {
            return Ok(existing);
        }

        let config = if settings.rate_limit.enabled {
            RateLimitConfig::per_minute(requests_per_minute, burst)
        } else {
            RateLimitConfig::disabled()
        };

        let limiter = Arc::new(
            RateLimiter::build_for_backend(
                config,
                settings.rate_limit.backend,
                &settings.rate_limit.redis_key_prefix,
                namespace.as_str(),
                cache_service,
            )
            .map_err(Error::BadRequest)?,
        );

        namespace.publish(ctx, limiter.clone());

        if settings.rate_limit.enabled && !limiter.is_distributed() {
            let limiter_for_cleanup = limiter.clone();
            tasks.push(tokio::spawn(async move {
                cleanup_task(limiter_for_cleanup).await;
            }));
        }

        Ok(limiter)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        OAUTH_RATE_LIMIT_PREFIXES, registered_auth_rate_limit_paths,
        validate_compiled_surface_contract,
    };
    use crate::common::settings::{RuntimeHostMode, RuntimeSettings, RustokSettings};
    use crate::modules::DeploymentSurfaceContract;
    use rustok_build::DeploymentProfile;
    use rustok_test_utils::db::setup_test_db_with_migrations;

    fn publish_test_host_runtime_context(
        ctx: &crate::services::server_runtime_context::ServerRuntimeContext,
        registry: &rustok_core::ModuleRegistry,
        extensions: &rustok_core::ModuleRuntimeExtensions,
    ) {
        let host = extensions.apply_to_host_runtime(
            rustok_api::HostRuntimeContext::new(ctx.db_clone())
                .with_shared_value(
                    crate::services::event_bus::transactional_event_bus_from_context(ctx),
                )
                .with_shared_value(registry.clone()),
        );
        ctx.shared_insert(crate::services::host_runtime::SharedHostRuntimeContext(
            host,
        ));
    }

    struct TestModuleWorkRegistration {
        fail: bool,
    }

    #[async_trait::async_trait]
    impl rustok_runtime::ModuleWorkRegistration for TestModuleWorkRegistration {
        async fn register(
            &self,
            _host: &rustok_runtime::HostRuntimeContext,
            _scheduler: &rustok_runtime::ModuleWorkScheduler,
        ) -> std::result::Result<(), rustok_runtime::ModuleWorkError> {
            if self.fail {
                return Err(rustok_runtime::ModuleWorkError::Source(
                    "test failure".into(),
                ));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn module_work_runtime_records_registration_and_host_mode() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ModuleWorkSchedulerRequirement, StopHandle,
        };
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
        use rustok_runtime::ModuleWorkRegistrations;
        use std::sync::Arc;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let registry = ModuleRegistry::new();
        let empty_ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let mut extensions = ModuleRuntimeExtensions::default();
        // Both a missing registration collection and an explicitly empty one
        // are valid and must not require a scheduler.
        for explicit_empty in [false, true] {
            if explicit_empty {
                extensions.insert(ModuleWorkRegistrations::default());
            }
            super::initialize_module_work_runtime(&empty_ctx, &registry, &extensions)
                .await
                .unwrap();
            assert!(
                !empty_ctx
                    .shared_get::<ModuleWorkSchedulerRequirement>()
                    .unwrap()
                    .0
            );
            assert!(!empty_ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        }

        let mut registrations = ModuleWorkRegistrations::default();
        registrations.register(Arc::new(TestModuleWorkRegistration { fail: false }));
        extensions.insert(registrations);
        for mode in [
            RuntimeHostMode::Full,
            RuntimeHostMode::Worker,
            RuntimeHostMode::Api,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
            RuntimeHostMode::RegistryOnly,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            let local = settings.runtime.runs_background_workers();
            let ctx = ServerRuntimeContext::new(db.clone(), settings);
            if local {
                publish_test_host_runtime_context(&ctx, &registry, &extensions);
            }
            super::initialize_module_work_runtime(&ctx, &registry, &extensions)
                .await
                .unwrap();
            assert!(
                ctx.shared_get::<ModuleWorkSchedulerRequirement>()
                    .unwrap()
                    .0
            );
            assert_eq!(ctx.shared_contains::<ModuleWorkSchedulerHandle>(), local);
            if local {
                assert_eq!(
                    ctx.shared_map::<ModuleWorkSchedulerHandle, _>(
                        ModuleWorkSchedulerHandle::is_finished,
                    ),
                    Some(false)
                );
                ctx.shared_get::<StopHandle>().unwrap().stop().await;
                let handle = ctx.shared_take::<ModuleWorkSchedulerHandle>().unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(2), handle.join())
                    .await
                    .expect("scheduler should stop")
                    .expect("scheduler task should not panic");
            }
        }

        let mut failing = ModuleWorkRegistrations::default();
        failing.register(Arc::new(TestModuleWorkRegistration { fail: true }));
        extensions.insert(failing);
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        publish_test_host_runtime_context(&ctx, &registry, &extensions);
        assert!(
            super::initialize_module_work_runtime(&ctx, &registry, &extensions)
                .await
                .is_err()
        );
        assert!(
            ctx.shared_get::<ModuleWorkSchedulerRequirement>()
                .unwrap()
                .0
        );
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());

        // A failed registration must not leave a permanent reservation.
        let mut retry = ModuleWorkRegistrations::default();
        retry.register(Arc::new(TestModuleWorkRegistration { fail: false }));
        extensions.insert(retry);
        super::initialize_module_work_runtime(&ctx, &registry, &extensions)
            .await
            .unwrap();
        assert!(ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        ctx.shared_get::<StopHandle>().unwrap().stop().await;
        let handle = ctx.shared_take::<ModuleWorkSchedulerHandle>().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle.join())
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn finished_module_work_scheduler_cannot_satisfy_repeat_bootstrap() {
        use super::ServerRuntimeContext;
        use crate::services::app_lifecycle::ModuleWorkSchedulerHandle;
        use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let finished = tokio::spawn(async {});
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while !finished.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("test scheduler task must finish");
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(finished));

        let error = super::initialize_module_work_runtime(
            &ctx,
            &ModuleRegistry::new(),
            &ModuleRuntimeExtensions::default(),
        )
        .await
        .expect_err("a terminated scheduler cannot be treated as initialized");
        assert!(error.to_string().contains("has terminated"));
        // Preserve the failed worker handle for shutdown accounting, even
        // if bootstrap is called again after the stop signal.
        assert!(ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        let stopped_error = super::initialize_module_work_runtime(
            &ctx,
            &ModuleRegistry::new(),
            &ModuleRuntimeExtensions::default(),
        )
        .await
        .expect_err("a retained scheduler must not report startup success during shutdown");
        assert!(stopped_error.to_string().contains("during server shutdown"));
        assert!(ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        ctx.shared_take::<ModuleWorkSchedulerHandle>()
            .unwrap()
            .join()
            .await
            .unwrap();
    }

    struct BlockingWorkRegistration {
        entered: tokio::sync::Notify,
        release: tokio::sync::Semaphore,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl BlockingWorkRegistration {
        fn new() -> Self {
            Self {
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Semaphore::new(0),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        async fn wait_until_entered(&self) {
            tokio::time::timeout(std::time::Duration::from_secs(2), self.entered.notified())
                .await
                .expect("registration should start");
        }
    }

    #[async_trait::async_trait]
    impl rustok_runtime::ModuleWorkRegistration for BlockingWorkRegistration {
        async fn register(
            &self,
            _host: &rustok_runtime::HostRuntimeContext,
            _scheduler: &rustok_runtime::ModuleWorkScheduler,
        ) -> std::result::Result<(), rustok_runtime::ModuleWorkError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.entered.notify_one();
            self.release
                .acquire()
                .await
                .expect("test semaphore open")
                .forget();
            Ok(())
        }
    }

    async fn blocking_module_work_fixture() -> (
        crate::services::server_runtime_context::ServerRuntimeContext,
        rustok_core::ModuleRegistry,
        rustok_core::ModuleRuntimeExtensions,
        std::sync::Arc<BlockingWorkRegistration>,
    ) {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            db,
            RustokSettings::default(),
        );
        let registry = rustok_core::ModuleRegistry::new();
        let registration = std::sync::Arc::new(BlockingWorkRegistration::new());
        let mut registrations = rustok_runtime::ModuleWorkRegistrations::default();
        registrations.register(registration.clone());
        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        extensions.insert(registrations);
        publish_test_host_runtime_context(&ctx, &registry, &extensions);
        (ctx, registry, extensions, registration)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_module_work_initialization_registers_only_once() {
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use std::future::{Future, poll_fn};
        use std::sync::atomic::Ordering;
        use std::task::Poll;

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        let (first_ctx, first_registry, first_extensions) =
            (ctx.clone(), registry.clone(), extensions.clone());
        let first = tokio::spawn(async move {
            super::initialize_module_work_runtime(&first_ctx, &first_registry, &first_extensions)
                .await
        });
        registration.wait_until_entered().await;

        // Poll a second initialization while the first is inside register_all.
        // It must wait for the same reservation rather than enter registration.
        let mut second = Box::pin(super::initialize_module_work_runtime(
            &ctx,
            &registry,
            &extensions,
        ));
        let state = poll_fn(|cx| Poll::Ready(second.as_mut().poll(cx))).await;
        assert!(state.is_pending());
        assert_eq!(registration.calls.load(Ordering::SeqCst), 1);
        registration.release.add_permits(1);
        first.await.unwrap().unwrap();
        second.await.unwrap();
        assert_eq!(registration.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            ctx.shared_map::<ModuleWorkSchedulerHandle, _>(ModuleWorkSchedulerHandle::is_finished),
            Some(false),
        );
        StopHandle::ensure(&ctx).stop().await;
        let handle = ctx.shared_take::<ModuleWorkSchedulerHandle>().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle.join())
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn cancelled_module_work_initialization_can_be_retried() {
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use std::sync::atomic::Ordering;

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        let (first_ctx, first_registry, first_extensions) =
            (ctx.clone(), registry.clone(), extensions.clone());
        let first = tokio::spawn(async move {
            super::initialize_module_work_runtime(&first_ctx, &first_registry, &first_extensions)
                .await
        });
        registration.wait_until_entered().await;
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        registration.release.add_permits(1);
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            super::initialize_module_work_runtime(&ctx, &registry, &extensions),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(registration.calls.load(Ordering::SeqCst), 2);
        StopHandle::ensure(&ctx).stop().await;
        let handle = ctx.shared_take::<ModuleWorkSchedulerHandle>().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle.join())
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn shutdown_during_module_work_registration_prevents_startup() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, StopHandle, shutdown_runtime_workers,
        };
        use std::sync::atomic::Ordering;

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        let (first_ctx, first_registry, first_extensions) =
            (ctx.clone(), registry.clone(), extensions.clone());
        let first = tokio::spawn(async move {
            super::initialize_module_work_runtime(&first_ctx, &first_registry, &first_extensions)
                .await
        });
        registration.wait_until_entered().await;

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            shutdown_runtime_workers(&ctx),
        )
        .await
        .expect("shutdown should cancel unpublished module work registration")
        .expect("runtime shutdown should succeed");
        assert!(StopHandle::ensure(&ctx).is_stopping());
        first.await.unwrap().unwrap();
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());

        // A later bootstrap cannot restart the scheduler in this stopped context.
        super::initialize_module_work_runtime(&ctx, &registry, &extensions)
            .await
            .unwrap();
        assert_eq!(registration.calls.load(Ordering::SeqCst), 1);
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[tokio::test]
    async fn shutdown_cancels_stuck_module_work_registration_behind_bootstrap_lock() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ServerBootstrapInitializationLock, shutdown_runtime_workers,
        };

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        let (first_ctx, first_registry, first_extensions) =
            (ctx.clone(), registry.clone(), extensions.clone());
        // Exercise the real router-bootstrap lock as well as the scheduler's
        // own registration lock. Shutdown must not be trapped behind the
        // outer lock while waiting for a stuck, unpublished registration.
        let bootstrap_initialization = ServerBootstrapInitializationLock::ensure(&first_ctx);
        let first = tokio::spawn(async move {
            let _bootstrap_guard = bootstrap_initialization.lock().await;
            super::initialize_module_work_runtime(&first_ctx, &first_registry, &first_extensions)
                .await
        });
        registration.wait_until_entered().await;
        // The callback has no completion signal. Shutdown must cancel the
        // unpublished registration and release both startup locks promptly.
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            shutdown_runtime_workers(&ctx),
        )
        .await
        .expect("stuck registration must not block shutdown indefinitely")
        .expect("runtime shutdown should succeed");
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        registration.release.add_permits(1);
        first.await.unwrap().unwrap();
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[tokio::test]
    async fn queued_module_work_startup_exits_on_stop_without_replacing_requirement() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ModuleWorkSchedulerInitializationLock,
            ModuleWorkSchedulerRequirement, StopHandle,
        };
        use std::sync::atomic::Ordering;

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        ctx.shared_insert(ModuleWorkSchedulerRequirement(false));
        let initialization = ModuleWorkSchedulerInitializationLock::ensure(&ctx);
        let _held = initialization.0.lock().await;
        let mut startup = Box::pin(super::initialize_module_work_runtime(
            &ctx,
            &registry,
            &extensions,
        ));
        assert!(futures_util::poll!(&mut startup).is_pending());

        StopHandle::ensure(&ctx).stop().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), startup)
            .await
            .expect("stop interrupts queued module work initialization")
            .expect("stopped startup without a task is a no-op");
        assert_eq!(registration.calls.load(Ordering::SeqCst), 0);
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
        assert!(
            !ctx.shared_get::<ModuleWorkSchedulerRequirement>()
                .unwrap()
                .0
        );
    }

    #[tokio::test]
    async fn shutdown_before_module_work_initialization_prevents_startup() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ModuleWorkSchedulerRequirement, shutdown_runtime_workers,
        };
        use std::sync::atomic::Ordering;

        let (ctx, registry, extensions, registration) = blocking_module_work_fixture().await;
        shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime shutdown should succeed");
        super::initialize_module_work_runtime(&ctx, &registry, &extensions)
            .await
            .unwrap();
        assert_eq!(registration.calls.load(Ordering::SeqCst), 0);
        assert!(
            ctx.shared_get::<ModuleWorkSchedulerRequirement>()
                .unwrap()
                .0
        );
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[test]
    fn compiled_surface_contract_rejects_missing_embedded_admin() {
        let contract = DeploymentSurfaceContract {
            profile: DeploymentProfile::ServerWithAdmin,
            embed_admin: true,
            embed_storefront: false,
        };

        let error = validate_compiled_surface_contract(&contract, false, true).unwrap_err();
        assert!(error.to_string().contains("without feature `embed-admin`"));
    }

    #[test]
    fn compiled_surface_contract_rejects_missing_embedded_storefront() {
        let contract = DeploymentSurfaceContract {
            profile: DeploymentProfile::ServerWithStorefront,
            embed_admin: false,
            embed_storefront: true,
        };

        let error = validate_compiled_surface_contract(&contract, true, false).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("without feature `embed-storefront`")
        );
    }

    #[test]
    fn compiled_surface_contract_accepts_matching_features() {
        let contract = DeploymentSurfaceContract {
            profile: DeploymentProfile::Monolith,
            embed_admin: true,
            embed_storefront: true,
        };

        assert!(validate_compiled_surface_contract(&contract, true, true).is_ok());
    }

    #[test]
    fn compiled_surface_contract_allows_headless_profile_without_embedded_ui_features() {
        let contract = DeploymentSurfaceContract {
            profile: DeploymentProfile::HeadlessApi,
            embed_admin: false,
            embed_storefront: false,
        };

        assert!(validate_compiled_surface_contract(&contract, false, false).is_ok());
    }

    #[cfg(feature = "mod-workflow")]
    #[test]
    fn workflow_cron_requires_an_installed_module_and_background_worker_profile() {
        for host_mode in [
            RuntimeHostMode::Api,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
        ] {
            let settings = RustokSettings {
                runtime: RuntimeSettings {
                    host_mode,
                    ..RuntimeSettings::default()
                },
                ..RustokSettings::default()
            };
            assert!(
                !super::workflow_cron_enabled(&settings, true),
                "workflow cron must stay disabled for {host_mode:?}"
            );
        }

        let settings = RustokSettings {
            runtime: RuntimeSettings {
                host_mode: RuntimeHostMode::Worker,
                background_workers: crate::common::settings::RuntimeBackgroundWorkerSettings {
                    workflow_cron_enabled: true,
                    ..Default::default()
                },
                ..RuntimeSettings::default()
            },
            ..RustokSettings::default()
        };
        assert!(super::workflow_cron_enabled(&settings, true));
        assert!(
            !super::workflow_cron_enabled(&settings, false),
            "workflow cron must stay disabled when the workflow module is absent from the active manifest"
        );
    }

    #[cfg(feature = "mod-workflow")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workflow_cron_initialization_is_idempotent_and_shutdown_is_terminal() {
        use crate::services::app_lifecycle::{
            WorkflowCronSchedulerHandle, shutdown_runtime_workers,
        };
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let db = setup_test_db_with_migrations::<rustok_migrations::SqliteTestMigrator>().await;
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        // Concurrent initializers must share one scheduler handle.
        let (first, second) = tokio::join!(
            super::init_workflow_runtime(&ctx),
            super::init_workflow_runtime(&ctx),
        );
        first.expect("first workflow cron initialization");
        second.expect("idempotent workflow cron initialization");
        let instance_id = ctx
            .shared_map::<WorkflowCronSchedulerHandle, _>(WorkflowCronSchedulerHandle::instance_id)
            .expect("workflow cron scheduler should be registered");
        assert_eq!(
            ctx.shared_map::<WorkflowCronSchedulerHandle, _>(
                WorkflowCronSchedulerHandle::instance_id
            ),
            Some(instance_id),
        );

        shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime shutdown should succeed");
        assert!(!ctx.shared_contains::<WorkflowCronSchedulerHandle>());

        // Shutdown is terminal for this runtime context, including late startup.
        super::init_workflow_runtime(&ctx).await.unwrap();
        assert!(!ctx.shared_contains::<WorkflowCronSchedulerHandle>());
    }

    #[cfg(feature = "mod-workflow")]
    #[tokio::test]
    async fn waiting_workflow_cron_startup_exits_on_stop_without_acquiring_lock() {
        use super::ServerRuntimeContext;
        use crate::services::app_lifecycle::{
            WorkflowCronSchedulerHandle, WorkflowCronSchedulerInitializationLock,
        };
        use crate::services::stop_handle::StopHandle;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let initialization = WorkflowCronSchedulerInitializationLock::ensure(&ctx);
        let _held = initialization.0.lock().await;
        let mut startup = Box::pin(super::init_workflow_runtime(&ctx));
        assert!(futures_util::poll!(&mut startup).is_pending());

        StopHandle::ensure(&ctx).stop().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), startup)
            .await
            .expect("shutdown interrupts queued workflow startup")
            .expect("stopped workflow startup without a handle is a no-op");
        assert!(!ctx.shared_contains::<WorkflowCronSchedulerHandle>());
    }

    #[cfg(feature = "mod-workflow")]
    #[tokio::test]
    async fn finished_workflow_cron_scheduler_fails_repeat_initialization() {
        use super::ServerRuntimeContext;
        use crate::services::app_lifecycle::WorkflowCronSchedulerHandle;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let finished = tokio::spawn(async {});
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while !finished.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("test cron task must finish");
        ctx.shared_insert(WorkflowCronSchedulerHandle::new(finished));

        let error = super::init_workflow_runtime(&ctx)
            .await
            .expect_err("a terminated cron scheduler cannot be treated as initialized");
        assert!(error.to_string().contains("has terminated"));
        assert!(ctx.shared_contains::<WorkflowCronSchedulerHandle>());
        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        let stopped_error = super::init_workflow_runtime(&ctx)
            .await
            .expect_err("a retained cron task must not report startup success during shutdown");
        assert!(stopped_error.to_string().contains("during server shutdown"));
        assert!(ctx.shared_contains::<WorkflowCronSchedulerHandle>());
        ctx.shared_take::<WorkflowCronSchedulerHandle>()
            .unwrap()
            .join()
            .await
            .unwrap();
    }

    #[test]
    fn auth_rate_limit_paths_follow_registered_routes() {
        use super::RateLimitPaths;
        use axum::http::Method;

        let RateLimitPaths::Registered {
            http_routes,
            native_paths,
        } = registered_auth_rate_limit_paths(
            [
                ("/api/fn/auth/new-credential", Method::POST),
                ("/api/fn/auth/new-read", Method::GET),
                ("/api/fn/auth/current-user", Method::POST),
                ("/api/fn/auth/graphql", Method::POST),
                ("/api/fn/admin/change-password", Method::POST),
            ],
            Some("/api/fn/admin/change-password"),
        )
        else {
            panic!("expected registered Auth routes");
        };
        let paths: Vec<_> = http_routes.into_iter().chain(native_paths).collect();
        for path in [
            "/api/auth/refresh",
            "/api/auth/change-password",
            "/api/auth/verify/request",
            "/api/auth/invite/accept",
            "/api/auth/sessions/{id}",
            "/api/graphql/ws",
            "/api/fn/auth/new-credential",
            "/api/fn/admin/change-password",
        ] {
            assert!(paths.contains(&path), "{path}");
        }
        for path in [
            "/api/auth/me",
            "/api/auth/history",
            "/api/auth/profile",
            "/api/fn/auth/unregistered",
            "/api/fn/auth/new-read",
            "/api/fn/auth/current-user",
            "/api/fn/auth/graphql",
        ] {
            assert!(!paths.contains(&path), "{path}");
        }
    }

    #[tokio::test]
    async fn native_and_rest_credential_routes_share_original_ip_budget() {
        use super::*;
        use axum::{
            Router,
            body::Body,
            extract::ConnectInfo,
            http::{Method, Request, StatusCode},
            middleware::from_fn_with_state,
        };
        use std::net::SocketAddr;
        use tower::ServiceExt;

        let mut settings = RustokSettings::default();
        settings.rate_limit.enabled = true;
        settings.rate_limit.backend = crate::common::settings::RateLimitBackendKind::Memory;
        settings.rate_limit.auth_requests_per_minute = 1;
        settings.rate_limit.auth_burst = 0;
        settings.rate_limit.requests_per_minute = 10;
        settings.rate_limit.burst = 0;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let cache = ensure_cache_service(&ctx);
        let mut layers = init_rate_limit_layers(&ctx, ctx.settings(), &cache, None)
            .expect("initialize canonical limiter policies");
        // The lightweight fixture need not link the optional embedded UIs.
        let policies = Arc::make_mut(&mut layers.combined_state.policies);
        let auth_policy = policies
            .iter_mut()
            .find(|policy| matches!(&policy.paths, RateLimitPaths::Registered { .. }))
            .expect("registered Auth limiter");
        let native_paths = [
            "/api/fn/auth/sign-in",
            "/api/fn/auth/sign-up",
            "/api/fn/auth/sign-out",
            "/api/fn/auth/refresh-token",
            "/api/fn/auth/accept-invite",
            "/api/fn/auth/forgot-password",
            "/api/fn/auth/confirm-password-reset",
            "/api/fn/auth/request-email-verification",
            "/api/fn/auth/confirm-email-verification",
            "/api/fn/admin/change-password",
        ];
        auth_policy.paths = registered_auth_rate_limit_paths(
            native_paths.into_iter().map(|path| (path, Method::POST)),
            Some("/api/fn/admin/change-password"),
        );
        let app = Router::new()
            .route(
                "/api/fn/{*fn_name}",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .route(
                "/api/auth/login",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .route(
                "/api/auth/sessions/{id}",
                axum::routing::delete(|| async { StatusCode::OK }),
            )
            .route(
                "/api/auth/sessions/revoke-all",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .fallback(|| async { StatusCode::OK })
            .layer(from_fn_with_state(
                layers.combined_state,
                crate::middleware::rate_limit::rate_limit_for_paths,
            ));

        let request = |method: Method, path: &str, peer: SocketAddr| {
            let mut request = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            request.extensions_mut().insert(ConnectInfo(peer));
            request
        };
        for (index, path) in native_paths
            .into_iter()
            .chain(["/api/auth/sessions/revoke-all"])
            .enumerate()
        {
            let peer = SocketAddr::from(([192, 0, 2, index as u8 + 1], 12345));
            let first = app
                .clone()
                .oneshot(request(Method::POST, path, peer))
                .await
                .unwrap();
            assert_eq!(first.status(), StatusCode::OK, "{path}");
            assert_eq!(first.headers()["x-ratelimit-limit"], "1", "{path}");

            let blocked = app
                .clone()
                .oneshot(request(
                    Method::DELETE,
                    "/api/auth/sessions/550e8400-e29b-41d4-a716-446655440000",
                    peer,
                ))
                .await
                .unwrap();
            assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");

            for unrelated in [
                "/api/fn/auth/current-user",
                "/api/fn/auth/sign-in-other",
                "/api/fn/auth/confirm-email-verification-other",
                "/api/fn/admin/update-profile",
                "/api/auth/sessions-other",
                "/api/auth/login/unregistered",
                "/api/auth/verify/request",
            ] {
                let response = app
                    .clone()
                    .oneshot(request(Method::POST, unrelated, peer))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{unrelated}");
                assert_eq!(response.headers()["x-ratelimit-limit"], "10");
            }
        }

        // A direct REST credential attempt must also exhaust the same budget
        // before a native request reaches its relay.
        let peer = SocketAddr::from(([192, 0, 2, 100], 12345));
        assert_eq!(
            app.clone()
                .oneshot(request(Method::POST, "/api/auth/login", peer))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.oneshot(request(Method::POST, "/api/fn/auth/sign-in", peer))
                .await
                .unwrap()
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        let registry = ctx.shared_get::<RateLimitCleanupTaskRegistry>().unwrap();
        for task in registry.close_and_take_tasks() {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    #[test]
    fn dedicated_oauth_rate_limit_covers_authorization_mutations() {
        for prefix in [
            "/api/oauth/token",
            "/api/oauth/revoke",
            "/api/oauth/authorize",
            "/api/oauth/consent",
            "/api/oauth/browser-session",
        ] {
            assert!(
                OAUTH_RATE_LIMIT_PREFIXES.contains(&prefix),
                "missing dedicated OAuth rate-limit prefix: {prefix}"
            );
        }
    }

    #[tokio::test]
    async fn repeated_rate_limit_initialization_preserves_counters_and_task_ownership() {
        use super::*;
        use crate::common::settings::RateLimitBackendKind;
        use crate::services::app_lifecycle::StopHandle;

        let mut settings = RustokSettings::default();
        settings.rate_limit.enabled = true;
        settings.rate_limit.backend = RateLimitBackendKind::Memory;
        settings.rate_limit.requests_per_minute = 1;
        settings.rate_limit.burst = 0;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let cache = ensure_cache_service(&ctx);

        let first = init_rate_limit_layers(&ctx, ctx.settings(), &cache, None)
            .expect("initial rate limiters");
        let limiter = crate::middleware::rate_limit::RateLimitNamespace::Api
            .resolve(&ctx)
            .unwrap();
        assert!(limiter.check_rate_limit("client").await.is_ok());

        let second = init_rate_limit_layers(&ctx, ctx.settings(), &cache, None)
            .expect("repeat rate limiter bootstrap");
        for (before, after) in first
            .combined_state
            .policies
            .iter()
            .zip(second.combined_state.policies.iter())
        {
            assert!(Arc::ptr_eq(&before.limiter, &after.limiter));
        }
        assert!(Arc::ptr_eq(
            &limiter,
            &crate::middleware::rate_limit::RateLimitNamespace::Api
                .resolve(&ctx)
                .unwrap(),
        ));
        assert!(matches!(
            limiter.check_rate_limit("client").await,
            Err(crate::middleware::rate_limit::RateLimitCheckError::Exceeded(_))
        ));

        let registry = ctx.shared_get::<RateLimitCleanupTaskRegistry>().unwrap();
        StopHandle::ensure(&ctx).stop().await;
        assert!(init_rate_limit_layers(&ctx, ctx.settings(), &cache, None).is_err());
        let tasks = registry.close_and_take_tasks();
        assert_eq!(tasks.len(), 4, "one cleanup task per memory namespace");
        for task in tasks {
            task.abort();
            drop(task.await);
        }
        assert!(registry.close_and_take_tasks().is_empty());
        assert!(init_rate_limit_layers(&ctx, ctx.settings(), &cache, None).is_err());
    }

    #[tokio::test]
    async fn registry_events_refuse_outbox_when_iggy_is_selected() {
        use crate::common::settings::EventDeliveryProfile;
        use crate::services::event_delivery_settings_service::event_delivery_settings_test_db;
        use rustok_core::events::ReliabilityLevel;
        use sea_orm::{ActiveModelTrait, Set};

        let db = event_delivery_settings_test_db().await;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::RegistryOnly;
        settings.events.delivery_profile = EventDeliveryProfile::Iggy;
        let ctx = super::ServerRuntimeContext::new(db.clone(), settings.clone());
        ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
            "iggy_connector",
        ]));
        assert!(
            super::registry_event_transport(&ctx)
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("bind its broker")
        );

        settings.events.delivery_profile = EventDeliveryProfile::Outbox;
        let ctx = super::ServerRuntimeContext::new(db, settings);
        ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
            "iggy_connector",
        ]));
        assert_eq!(
            super::registry_event_transport(&ctx)
                .await
                .unwrap()
                .reliability_level(),
            ReliabilityLevel::Outbox
        );

        // Model a persisted switch made by a worker host. This registry cannot
        // admit it without a bound journal, regardless of its bootstrap default.
        let now = chrono::Utc::now().fixed_offset();
        crate::models::_entities::event_delivery_settings::ActiveModel {
            id: Set(1),
            profile: Set("iggy".to_string()),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(ctx.db())
        .await
        .unwrap();
        assert!(
            super::registry_event_transport(&ctx)
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("bind its broker")
        );
    }

    #[tokio::test]
    async fn bootstrap_registry_only_runtime_forces_headless_surfaces() {
        let settings = RustokSettings {
            runtime: RuntimeSettings {
                host_mode: RuntimeHostMode::RegistryOnly,
                ..RuntimeSettings::default()
            },
            ..RustokSettings::default()
        };

        let db = setup_test_db_with_migrations::<rustok_migrations::SqliteTestMigrator>().await;
        let runtime_ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            db,
            settings.clone(),
        );
        let auth_config =
            crate::auth::test_auth_config("test-secret-must-be-at-least-32-bytes-long".to_string());
        let runtime = super::bootstrap_app_runtime(runtime_ctx.clone(), auth_config.clone())
            .await
            .expect("registry-only runtime should bootstrap");
        let extensions = runtime_ctx.module_runtime_extensions();
        let published_settings = runtime_ctx
            .shared_get::<super::SharedRustokSettings>()
            .expect("typed settings published during bootstrap");
        assert!(std::sync::Arc::ptr_eq(
            &published_settings.0,
            &runtime_ctx.settings_arc()
        ));
        let error = super::bootstrap_app_runtime(runtime_ctx.clone(), auth_config)
            .await
            .err()
            .expect("repeat runtime bootstrap must be rejected");
        assert!(error.to_string().contains("fresh runtime context"));
        assert!(std::sync::Arc::ptr_eq(
            &extensions,
            &runtime_ctx.module_runtime_extensions()
        ));
        assert!(runtime.graphql_schema.is_none());
        assert!(!runtime_ctx.shared_contains::<crate::graphql::SharedGraphqlSchema>());
        assert!(!runtime_ctx.shared_contains::<
            crate::services::field_definition_cache::FieldDefinitionCacheInvalidationHandle,
        >());
        assert!(!runtime_ctx.shared_contains::<
            crate::services::field_definition_cache::FieldDefinitionCacheGenerationReconciliationHandle,
        >());
        assert!(super::init_graphql_schema(&runtime_ctx).is_err());
        let flex_worker = crate::services::app_lifecycle::runtime_worker_snapshots(&runtime_ctx)
            .into_iter()
            .find(|worker| worker.name == "field_definition_cache_generation")
            .expect("canonical Flex worker inventory entry");
        assert!(!flex_worker.required);
        assert!(flex_worker.finished.is_none());
        crate::services::app_lifecycle::shutdown_runtime_workers(&runtime_ctx)
            .await
            .expect("runtime shutdown should succeed");

        assert_eq!(
            runtime.deployment_surfaces.profile,
            DeploymentProfile::HeadlessApi
        );
        assert!(!runtime.deployment_surfaces.embed_admin);
        assert!(!runtime.deployment_surfaces.embed_storefront);
    }
}
