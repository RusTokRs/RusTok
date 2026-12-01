use std::sync::Arc;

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
    if let Some(shared) = ctx.shared_get::<SharedGraphqlSchema>() {
        return Ok(shared.0.clone());
    }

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
    let host_runtime = host_runtime_context_from_context(ctx)?;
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
    let alloy_runtime = alloy_runtime_from_context(ctx);
    let static_module_registry_reader =
        static_module_registry_reader_from_context(ctx, registry);

    let graphql_runtime_inputs =
        rustok_api::graphql::GraphqlRuntimeInputs::new(host_runtime);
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
        alloy_release_governance: alloy_release_governance_from_ctx(ctx),
        #[cfg(feature = "mod-alloy")]
        alloy_published_rhai_source: alloy_published_rhai_source_from_ctx(ctx),
        #[cfg(all(
            feature = "mod-content",
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-comments"
        ))]
        content_orchestration: content_orchestration_from_ctx(ctx),
        #[cfg(all(feature = "mod-content", feature = "mod-blog", feature = "mod-forum"))]
        canonical_route_resolver: canonical_route_resolver_from_ctx(ctx),
        #[cfg(feature = "mod-media")]
        storage: storage_from_ctx(ctx),
    }));

    tracing::debug!("GraphQL schema composition initialized successfully");
    ctx.shared_insert(SharedGraphqlSchema(schema.clone()));

    Ok(schema)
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

#[cfg(feature = "mod-alloy")]
fn alloy_runtime_from_context(ctx: &ServerRuntimeContext) -> Option<alloy::SharedAlloyRuntime> {
    ctx.shared_get::<alloy::SharedAlloyRuntime>()
}

#[cfg(all(test, feature = "mod-alloy"))]
mod alloy_runtime_boundary_tests {
    use sea_orm::Database;

    use super::alloy_runtime_from_context;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[tokio::test]
    async fn missing_alloy_runtime_remains_absent() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("test database should connect");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        assert!(alloy_runtime_from_context(&ctx).is_none());
    }
}

#[cfg(all(test, feature = "mod-alloy"))]
mod alloy_published_source_boundary_tests {
    use sea_orm::Database;

    use super::alloy_published_rhai_source_from_ctx;
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[tokio::test]
    async fn missing_storage_remains_unavailable_for_published_rhai_source() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("test database should connect");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        assert!(alloy_published_rhai_source_from_ctx(&ctx).is_none());
    }
}

#[cfg(feature = "mod-alloy")]
fn alloy_release_governance_from_ctx(
    ctx: &ServerRuntimeContext,
) -> alloy::AlloyReleaseGovernanceHandle {
    crate::services::registry_governance::alloy_release_governance_handle(ctx.db_clone())
}

#[cfg(feature = "mod-alloy")]
fn alloy_published_rhai_source_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Option<alloy::AlloyPublishedRhaiSourceProviderHandle> {
    let storage = ctx.shared_get::<rustok_storage::StorageRuntime>()?;
    Some(
        crate::services::registry_governance::alloy_published_rhai_source_provider_handle(
            ctx.db_clone(),
            storage,
        ),
    )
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

#[cfg(all(feature = "mod-content", feature = "mod-blog", feature = "mod-forum"))]
fn canonical_route_resolver_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Option<rustok_content::SharedCanonicalRouteResolver> {
    ctx.shared_get::<rustok_content::SharedCanonicalRouteResolver>()
}

