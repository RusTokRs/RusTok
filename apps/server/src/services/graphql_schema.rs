use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};
use crate::graphql::auth_rate_limit::auth_graphql_rate_limiter_from_context;
#[cfg(feature = "mod-blog")]
use crate::graphql::blog_rate_limit::blog_graphql_rate_limiter_from_context;
use crate::graphql::rbac_runtime::rbac_graphql_role_writer_from_context;
use crate::graphql::search_rate_limit::search_graphql_rate_limiter_from_context;
use crate::graphql::{AppSchema, GraphqlSchemaDependencies, SharedGraphqlSchema, build_schema};
use crate::services::app_lifecycle::StopHandle;
use crate::services::build_event_hub::build_event_hub_from_context;
use crate::services::event_bus::{event_bus_from_context, transactional_event_bus_from_context};
use crate::services::field_definition_cache::SharedFieldDefinitionCache;
use crate::services::host_runtime::host_runtime_context_from_context;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::static_module_registry::static_module_registry_reader_from_context;
use rustok_core::ModuleRuntimeExtensions;

#[derive(Clone, Default)]
struct GraphqlSchemaCompositionLock(Arc<Mutex<()>>);

/// Compose the GraphQL schema from already-published host services.
///
/// This function deliberately does not create providers, initialize caches,
/// or start reconciliation workers. Those belong to host bootstrap.
pub fn init_graphql_schema(ctx: &ServerRuntimeContext) -> Result<Arc<AppSchema>> {
    if !ctx.settings().runtime.serves_http() {
        return Err(Error::BadRequest(
            "Runtime host mode does not serve GraphQL".to_string(),
        ));
    }
    compose_schema_once(ctx, || compose_graphql_schema(ctx))
}

fn compose_schema_once(
    ctx: &ServerRuntimeContext,
    compose: impl FnOnce() -> Result<Arc<AppSchema>>,
) -> Result<Arc<AppSchema>> {
    if let Some(shared) = ctx.shared_get::<SharedGraphqlSchema>() {
        return Ok(shared.0);
    }

    // Composition reads other shared services. Never execute it while
    // holding the typed registry's internal write lock.
    let lock = ctx.shared_get_or_insert_with(GraphqlSchemaCompositionLock::default);
    let _guard = lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(shared) = ctx.shared_get::<SharedGraphqlSchema>() {
        return Ok(shared.0);
    }

    let schema = compose()?;
    ctx.shared_insert(SharedGraphqlSchema(schema.clone()));
    Ok(schema)
}

fn compose_graphql_schema(ctx: &ServerRuntimeContext) -> Result<Arc<AppSchema>> {
    tracing::debug!("Initializing GraphQL schema from the published host runtime");

    let registry = ctx.shared_get::<rustok_core::ModuleRegistry>().ok_or_else(|| {
        Error::Message(
            "ModuleRegistry is unavailable; GraphQL schema composition requires boot-owned registry state"
                .to_string(),
        )
    })?;
    let runtime_extensions = ctx.shared_get::<Arc<ModuleRuntimeExtensions>>().ok_or_else(|| {
        Error::Message(
            "ModuleRuntimeExtensions is unavailable; GraphQL schema composition requires boot-owned extensions".to_string(),
        )
    })?;
    // This is an access gate, not a cursor/list projection. A cached view can
    // outlive a disable committed on another host, so resolve against the owner
    // for the active request.
    let host_runtime = host_runtime_context_from_context(ctx)?;
    if host_runtime
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .is_none()
    {
        return Err(Error::Message(
            "Effective module policy reader is unavailable; serving host composition must publish it before GraphQL schema construction".to_string(),
        ));
    }
    let field_definition_cache = ctx
        .shared_get::<SharedFieldDefinitionCache>()
        .map(|shared| (*shared.0).clone())
        .ok_or_else(|| {
            Error::Message(
                "FieldDefinitionCache is unavailable; serving runtime services must initialize before GraphQL schema construction"
                    .to_string(),
            )
        })?;
    let stop_handle = ctx.shared_get::<StopHandle>().ok_or_else(|| {
        Error::Message(
            "StopHandle is unavailable; serving runtime lifecycle must initialize before GraphQL schema construction"
                .to_string(),
        )
    })?;

    let event_bus = event_bus_from_context(ctx);
    let transactional_event_bus = transactional_event_bus_from_context(ctx);
    #[cfg(feature = "mod-alloy")]
    let alloy_runtime = host_runtime.shared_get::<alloy::SharedAlloyRuntime>();
    #[cfg(feature = "mod-alloy")]
    let alloy_release_governance = host_runtime.shared_get::<alloy::AlloyReleaseGovernanceHandle>();
    #[cfg(feature = "mod-alloy")]
    let alloy_published_rhai_source =
        host_runtime.shared_get::<alloy::AlloyPublishedRhaiSourceProviderHandle>();
    let static_module_registry_reader = static_module_registry_reader_from_context(ctx, registry);

    let graphql_runtime_inputs = rustok_api::graphql::GraphqlRuntimeInputs::new(host_runtime);
    let schema = Arc::new(build_schema(GraphqlSchemaDependencies {
        db: ctx.db_clone(),
        event_bus: event_bus.clone(),
        transactional_event_bus,
        graphql_runtime_inputs,
        static_module_registry_reader,
        build_event_hub: build_event_hub_from_context(ctx),
        field_definition_cache,
        runtime_extensions,
        stop_handle,
        rbac_role_writer: rbac_graphql_role_writer_from_context(ctx),
        rbac_module_availability:
            crate::services::rbac_module_availability::rbac_module_availability_handle(ctx),
        search_rate_limiter: search_graphql_rate_limiter_from_context(ctx),
        auth_rate_limiter: auth_graphql_rate_limiter_from_context(ctx),
        #[cfg(feature = "mod-blog")]
        blog_rate_limiter: blog_graphql_rate_limiter_from_context(ctx),
        #[cfg(feature = "mod-alloy")]
        alloy_runtime,
        #[cfg(feature = "mod-alloy")]
        alloy_release_governance,
        #[cfg(feature = "mod-alloy")]
        alloy_published_rhai_source,
        #[cfg(all(
            feature = "mod-content",
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-comments"
        ))]
        content_orchestration: content_orchestration_from_ctx(ctx),
        #[cfg(all(
            feature = "mod-content",
            any(feature = "mod-blog", feature = "mod-forum")
        ))]
        canonical_route_resolver: canonical_route_resolver_from_ctx(ctx),
        #[cfg(feature = "mod-media")]
        storage: storage_from_ctx(ctx),
    }));

    tracing::debug!("GraphQL schema composition initialized successfully");
    Ok(schema)
}

#[cfg(test)]
mod composition_tests {
    use super::*;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    fn test_schema() -> Arc<AppSchema> {
        use crate::graphql::schema::{Mutation, Query, Subscription};
        Arc::new(
            AppSchema::build(
                Query::default(),
                Mutation::default(),
                Subscription::default(),
            )
            .finish(),
        )
    }

    #[test]
    fn concurrent_schema_composition_publishes_one_identity() {
        let ctx = ServerRuntimeContext::new(Default::default(), Default::default());
        let barrier = Barrier::new(8);
        let attempts = AtomicUsize::new(0);
        let schemas = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..8)
                .map(|_| {
                    let ctx = &ctx;
                    let barrier = &barrier;
                    let attempts = &attempts;
                    scope.spawn(move || {
                        barrier.wait();
                        compose_schema_once(ctx, || {
                            attempts.fetch_add(1, Ordering::SeqCst);
                            Ok(test_schema())
                        })
                        .unwrap()
                    })
                })
                .collect();
            callers
                .into_iter()
                .map(|caller| caller.join().unwrap())
                .collect::<Vec<_>>()
        });
        let published = ctx.shared_get::<SharedGraphqlSchema>().unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(
            schemas
                .iter()
                .all(|schema| Arc::ptr_eq(schema, &published.0))
        );
    }

    #[test]
    fn failed_schema_composition_does_not_publish_a_schema() {
        let ctx = ServerRuntimeContext::new(Default::default(), Default::default());
        assert!(compose_schema_once(&ctx, || Err(Error::Message("test failure".into()))).is_err());
        assert!(!ctx.shared_contains::<SharedGraphqlSchema>());
        let schema = compose_schema_once(&ctx, || Ok(test_schema())).unwrap();
        assert!(Arc::ptr_eq(
            &schema,
            &ctx.shared_get::<SharedGraphqlSchema>().unwrap().0
        ));
    }
}

#[cfg(feature = "mod-media")]
fn storage_from_ctx(ctx: &ServerRuntimeContext) -> Option<rustok_storage::StorageRuntime> {
    ctx.shared_get::<rustok_storage::StorageRuntime>()
}

#[cfg(all(test, feature = "mod-media"))]
mod storage_runtime_boundary_tests {
    use sea_orm::Database;

    use super::storage_from_ctx;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[tokio::test]
    async fn missing_storage_remains_absent() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("test database should connect");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        assert!(storage_from_ctx(&ctx).is_none());
    }
}

#[cfg(all(
    feature = "mod-content",
    feature = "mod-blog",
    feature = "mod-forum",
    feature = "mod-comments"
))]
fn content_orchestration_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Option<rustok_content_orchestration::SharedContentOrchestrationService> {
    ctx.shared_get::<rustok_content_orchestration::SharedContentOrchestrationService>()
}

#[cfg(all(
    feature = "mod-content",
    any(feature = "mod-blog", feature = "mod-forum")
))]
fn canonical_route_resolver_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Option<rustok_content::SharedCanonicalRouteResolver> {
    ctx.shared_get::<rustok_content::SharedCanonicalRouteResolver>()
}
