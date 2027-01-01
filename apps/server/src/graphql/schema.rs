use async_graphql::{
    MergedObject, MergedSubscription, Schema, dataloader::DataLoader, extensions::Analyzer,
};
use rustok_core::ModuleRuntimeExtensions;
use sea_orm::DatabaseConnection;
use std::sync::Arc;

use rustok_core::EventBus;
use rustok_core::events::TransactionalEventBus;
use rustok_modules::SharedStaticModuleRegistryReader;
#[cfg(feature = "mod-profiles")]
use rustok_profiles::ProfileSummaryLoader;
#[cfg(feature = "mod-profiles")]
use rustok_profiles::ProfileTaxonomyRuntime;
#[cfg(feature = "mod-profiles")]
use rustok_social_graph_ports::SocialGraphPrivacyRuntime;

#[cfg(feature = "mod-media")]
use rustok_storage::StorageRuntime;

mod schema_codegen {
    include!(concat!(env!("OUT_DIR"), "/graphql_schema_codegen.rs"));
}

use super::artifact_security::{ArtifactSecurityMutation, ArtifactSecurityQuery};
use super::forum_principal_security::ForumPrincipalPolicy;
use super::index_drift_diagnosis::IndexDriftDiagnosisMutation;
use super::index_drift_source_page_diagnosis::IndexDriftSourcePageDiagnosisMutation;
use super::index_replay::IndexReplayMutation;
use super::legacy_disable_user::LegacyDisableUserPolicy;
use super::loaders::{PrimaryUserRoleBatching, TenantNameLoader};
#[cfg(feature = "mod-moderation")]
use super::moderation_recovery::ModerationRecoveryMutation;
use super::module_rollback::ModuleRollbackMutation;
use super::module_security::GraphqlModuleSecurityPolicy;
use super::module_settings_cas::ModuleSettingsCasMutation;
use super::mutations::RootMutation;
use super::observability::GraphqlObservability;
use super::principal_tenant_security::GraphqlPrincipalTenantPolicy;
#[cfg(feature = "mod-profiles")]
use super::profile_summary_policy::ProfileSummaryAudiencePolicy;
use super::queries::RootQuery;
use super::security::GraphqlSecurityPolicy;
use super::settings::{SettingsMutation, SettingsQuery};
use super::starter::StarterMutation;
use super::storefront_principal_security::StorefrontPrincipalPolicy;
use super::subscriptions::BuildSubscription;
use super::system::SystemQuery;
use super::tenant_security::GraphqlTenantPolicy;
use crate::services::app_lifecycle::StopHandle;
use crate::services::build_event_hub::BuildEventHub;
use crate::services::field_definition_cache::FieldDefinitionCache;
#[cfg(feature = "mod-flex")]
use crate::services::field_definition_registry_bootstrap::build_governed_field_def_registry;
#[cfg(feature = "mod-flex")]
use crate::services::flex_attached_values::FlexAttachedValuesGraphqlAdapter;
#[cfg(feature = "mod-flex")]
use crate::services::flex_standalone_service::FlexStandaloneSeaOrmService;
#[cfg(feature = "mod-flex")]
use flex::graphql::FlexGraphqlRuntime;
use rustok_auth::graphql::{
    AuthGraphqlRateLimitPolicy, AuthGraphqlRateLimiterHandle, AuthMutation, AuthQuery,
    OAuthMutation, OAuthQuery,
};
#[cfg(feature = "mod-blog")]
use rustok_blog::graphql::{BlogGraphqlRateLimitPolicy, BlogGraphqlRateLimiterHandle};
#[cfg(feature = "mod-forum")]
use rustok_forum::graphql::ForumGraphqlErrorExtension;
#[cfg(feature = "mcp-host")]
use rustok_mcp::graphql::{McpMutation, McpQuery};
use rustok_rbac::graphql::{
    RbacGraphqlRoleWriterHandle, RbacModuleAvailabilityHandle, RbacMutation, RbacQuery,
};
#[cfg(feature = "mod-forum")]
use rustok_search::graphql::ForumSearchProjectionReconciliationQuery;
use rustok_search::graphql::{SearchMutationRoot, SearchQueryRoot};
use rustok_search::storefront_rate_limit::SearchRateLimiterHandle;

/// Slugs used for runtime `tenant_modules.is_enabled()` guards.
pub mod module_slug {
    pub const COMMERCE: &str = "commerce";
    pub const CONTENT: &str = "content";
    pub const BLOG: &str = "blog";
    pub const FORUM: &str = "forum";
    pub const PAGES: &str = "pages";
    pub const MEDIA: &str = "media";
    pub const WORKFLOW: &str = "workflow";
}

#[derive(MergedObject, Default)]
pub struct Query(
    RootQuery,
    ArtifactSecurityQuery,
    SearchQueryRoot,
    #[cfg(feature = "mod-forum")] ForumSearchProjectionReconciliationQuery,
    AuthQuery,
    OAuthQuery,
    #[cfg(feature = "mcp-host")] McpQuery,
    RbacQuery,
    SettingsQuery,
    SystemQuery,
    rustok_backup::graphql::BackupQuery,
    schema_codegen::OptionalModuleQuery,
);

#[derive(MergedObject, Default)]
pub struct Mutation(
    RootMutation,
    ArtifactSecurityMutation,
    IndexDriftDiagnosisMutation,
    ModuleRollbackMutation,
    ModuleSettingsCasMutation,
    IndexDriftSourcePageDiagnosisMutation,
    IndexReplayMutation,
    #[cfg(feature = "mod-moderation")] ModerationRecoveryMutation,
    #[cfg(all(
        feature = "mod-content",
        feature = "mod-blog",
        feature = "mod-forum",
        feature = "mod-comments"
    ))]
    rustok_content_orchestration::graphql::ContentOrchestrationMutation,
    SearchMutationRoot,
    AuthMutation,
    OAuthMutation,
    #[cfg(feature = "mcp-host")] McpMutation,
    RbacMutation,
    SettingsMutation,
    StarterMutation,
    rustok_backup::graphql::BackupMutation,
    schema_codegen::OptionalModuleMutation,
);

#[derive(MergedSubscription, Default)]
pub struct Subscription(
    BuildSubscription,
    schema_codegen::OptionalModuleSubscription,
);

pub type AppSchema = Schema<Query, Mutation, Subscription>;

#[derive(Clone)]
pub struct SharedGraphqlSchema(pub Arc<AppSchema>);

pub struct GraphqlSchemaDependencies {
    pub db: DatabaseConnection,
    pub event_bus: EventBus,
    pub transactional_event_bus: TransactionalEventBus,
    pub graphql_runtime_inputs: rustok_api::graphql::GraphqlRuntimeInputs,
    pub static_module_registry_reader: SharedStaticModuleRegistryReader,
    pub build_event_hub: Arc<BuildEventHub>,
    pub field_definition_cache: FieldDefinitionCache,
    pub runtime_extensions: Arc<ModuleRuntimeExtensions>,
    pub stop_handle: StopHandle,
    pub rbac_role_writer: RbacGraphqlRoleWriterHandle,
    pub rbac_module_availability: Option<RbacModuleAvailabilityHandle>,
    pub search_rate_limiter: Option<SearchRateLimiterHandle>,
    pub auth_rate_limiter: Option<AuthGraphqlRateLimiterHandle>,
    #[cfg(feature = "mod-blog")]
    pub blog_rate_limiter: Option<BlogGraphqlRateLimiterHandle>,
    #[cfg(feature = "mod-alloy")]
    pub alloy_runtime: Option<alloy::SharedAlloyRuntime>,
    #[cfg(feature = "mod-alloy")]
    pub alloy_release_governance: Option<alloy::AlloyReleaseGovernanceHandle>,
    #[cfg(feature = "mod-alloy")]
    pub alloy_published_rhai_source: Option<alloy::AlloyPublishedRhaiSourceProviderHandle>,
    #[cfg(all(
        feature = "mod-content",
        feature = "mod-blog",
        feature = "mod-forum",
        feature = "mod-comments"
    ))]
    pub content_orchestration:
        Option<rustok_content_orchestration::SharedContentOrchestrationService>,
    #[cfg(all(
        feature = "mod-content",
        any(feature = "mod-blog", feature = "mod-forum")
    ))]
    pub canonical_route_resolver: Option<rustok_content::SharedCanonicalRouteResolver>,
    #[cfg(feature = "mod-media")]
    pub storage: Option<StorageRuntime>,
}

pub fn build_schema(dependencies: GraphqlSchemaDependencies) -> crate::error::Result<AppSchema> {
    let GraphqlSchemaDependencies {
        db,
        event_bus,
        transactional_event_bus,
        graphql_runtime_inputs,
        static_module_registry_reader,
        build_event_hub,
        field_definition_cache,
        runtime_extensions,
        stop_handle,
        rbac_role_writer,
        rbac_module_availability,
        search_rate_limiter,
        auth_rate_limiter,
        #[cfg(feature = "mod-blog")]
        blog_rate_limiter,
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
        content_orchestration,
        #[cfg(all(
            feature = "mod-content",
            any(feature = "mod-blog", feature = "mod-forum")
        ))]
        canonical_route_resolver,
        #[cfg(feature = "mod-media")]
        storage,
    } = dependencies;
    // INVARIANT: module marketplace catalog is populated during runtime startup prior to GraphQL build.
    let marketplace_catalog = graphql_runtime_inputs
        .shared_get::<rustok_modules::SharedModuleMarketplaceCatalog>()
        .expect("module marketplace catalog must be composed before GraphQL schema construction");
    // Search composes its audience corpus once at boot: the declaration and the gated
    // policies are inserted into the host runtime by
    // `materialize_prepared_runtime_extensions_with_host_providers`. The schema must hand that
    // registry to every request, otherwise the storefront fields cannot tell which
    // source modules are gated and would have to fail closed on every query. Search is a
    // required module, so the manifest `runtime_data_factory` hook does not cover it and
    // the attachment is explicit here.
    // INVARIANT: search audience registry is registered during host provider runtime extensions initialization.
    let search_audience_registry = graphql_runtime_inputs
        .shared_get::<rustok_search::SearchAudienceRegistry>()
        .expect("search audience registry must be composed before GraphQL schema construction");
    #[cfg(not(feature = "mod-flex"))]
    let _ = field_definition_cache;
    #[cfg(feature = "mod-flex")]
    let flex_runtime = {
        type Locales = rustok_tenant_ports::SharedTenantLocalePolicyTransactionPort<
            sea_orm::DatabaseTransaction,
        >;
        let locales = graphql_runtime_inputs
            .shared_get::<Option<Locales>>()
            .unwrap_or_else(|| graphql_runtime_inputs.shared_get());
        let attached_values = FlexAttachedValuesGraphqlAdapter::new_governed(
            db.clone(),
            graphql_runtime_inputs.shared_get::<rustok_core::ModuleRegistry>(),
            graphql_runtime_inputs
                .shared_get::<flex_ports::FlexDonorRegistry>()
                .unwrap_or_default(),
            locales.clone(),
        )
        .with_donor_values_port(graphql_runtime_inputs.shared_get());
        #[cfg(feature = "mod-taxonomy")]
        let attached_values =
            attached_values.with_category_runtime(graphql_runtime_inputs.shared_get());
        #[cfg(feature = "mod-accounting")]
        let attached_values = attached_values.with_accounting_annotations(
            graphql_runtime_inputs
                .shared_get::<Option<
                    rustok_accounting_ports::SharedAccountingDocumentAnnotationsPort<
                        sea_orm::DatabaseTransaction,
                    >,
                >>()
                .unwrap_or_else(|| graphql_runtime_inputs.shared_get()),
        );
        #[cfg(feature = "mod-product")]
        let attached_values = attached_values.with_product_ports(
            graphql_runtime_inputs
                .shared_get::<rustok_product::ProductCatalogReadRuntime>()
                .and_then(|runtime| runtime.attached_values_read_port()),
            graphql_runtime_inputs
                .shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                .and_then(|runtime| {
                    let admission = graphql_runtime_inputs
                        .shared_get::<rustok_core::ModuleRegistry>()
                        .map(|registry| crate::services::effective_module_policy::ProductFlexWriteAdmission::shared(registry, locales.clone()));
                    runtime
                        .attached_values_write_port(admission)
                        .map(|port| (runtime.profile(), port))
                }),
        );
        let runtime = FlexGraphqlRuntime::new(
            Arc::new(FlexStandaloneSeaOrmService::new_governed(
                db.clone(),
                Arc::new(transactional_event_bus.clone()),
                graphql_runtime_inputs.shared_get::<rustok_core::ModuleRegistry>(),
                locales,
            )),
            db.clone(),
            build_governed_field_def_registry(
                &transactional_event_bus,
                graphql_runtime_inputs.shared_get::<rustok_core::ModuleRegistry>(),
                graphql_runtime_inputs.shared_get::<flex_ports::FlexDonorRegistry>(),
            )?,
            Arc::new(field_definition_cache),
            Arc::new(attached_values),
        );
        type DefinitionRead = flex_ports::SharedFlexDefinitionReadPort;
        let runtime = match graphql_runtime_inputs
            .shared_get::<Option<DefinitionRead>>()
            .or_else(|| {
                graphql_runtime_inputs
                    .shared_get::<DefinitionRead>()
                    .map(Some)
            }) {
            Some(selected) => runtime.with_selected_definition_read(selected),
            None => runtime,
        };
        type DefinitionCreate = flex_ports::SharedFlexDefinitionCreatePort;
        let runtime = match graphql_runtime_inputs
            .shared_get::<Option<DefinitionCreate>>()
            .or_else(|| {
                graphql_runtime_inputs
                    .shared_get::<DefinitionCreate>()
                    .map(Some)
            }) {
            Some(selected) => runtime.with_selected_definition_create(selected),
            None => runtime,
        };
        type DefinitionUpdate = flex_ports::SharedFlexDefinitionUpdatePort;
        let runtime = match graphql_runtime_inputs
            .shared_get::<Option<DefinitionUpdate>>()
            .or_else(|| {
                graphql_runtime_inputs
                    .shared_get::<DefinitionUpdate>()
                    .map(Some)
            }) {
            Some(selected) => runtime.with_selected_definition_update(selected),
            None => runtime,
        };
        type DefinitionDeactivate = flex_ports::SharedFlexDefinitionDeactivatePort;
        let runtime = match graphql_runtime_inputs
            .shared_get::<Option<DefinitionDeactivate>>()
            .or_else(|| {
                graphql_runtime_inputs
                    .shared_get::<DefinitionDeactivate>()
                    .map(Some)
            }) {
            Some(selected) => runtime.with_selected_definition_deactivate(selected),
            None => runtime,
        };
        type DefinitionReorder = flex_ports::SharedFlexDefinitionReorderPort;
        match graphql_runtime_inputs
            .shared_get::<Option<DefinitionReorder>>()
            .or_else(|| {
                graphql_runtime_inputs
                    .shared_get::<DefinitionReorder>()
                    .map(Some)
            }) {
            Some(selected) => runtime.with_selected_definition_reorder(selected),
            None => runtime,
        }
    };
    let builder = Schema::build(
        Query::default(),
        Mutation::default(),
        Subscription::default(),
    )
    .limit_depth(12)
    .limit_complexity(600)
    .extension(Analyzer)
    .extension(GraphqlPrincipalTenantPolicy)
    .extension(GraphqlTenantPolicy)
    .extension(GraphqlSecurityPolicy)
    .extension(GraphqlModuleSecurityPolicy)
    .extension(LegacyDisableUserPolicy)
    .extension(StorefrontPrincipalPolicy)
    .extension(ForumPrincipalPolicy)
    .extension(GraphqlObservability)
    .extension(PrimaryUserRoleBatching)
    // DataLoaders for efficient batched queries
    .data(DataLoader::new(
        TenantNameLoader::new(db.clone()),
        tokio::spawn,
    ));

    #[cfg(feature = "mod-forum")]
    let builder = builder.extension(ForumGraphqlErrorExtension);

    let builder = builder.extension(AuthGraphqlRateLimitPolicy::new(auth_rate_limiter));

    #[cfg(feature = "mod-blog")]
    let builder = builder.extension(BlogGraphqlRateLimitPolicy::new(blog_rate_limiter));

    #[cfg(feature = "mod-profiles")]
    let builder = builder.extension(ProfileSummaryAudiencePolicy);

    #[cfg(feature = "mod-profiles")]
    let builder = {
        let graph = graphql_runtime_inputs.shared_get::<SocialGraphPrivacyRuntime>();
        let taxonomy = graphql_runtime_inputs.shared_get::<ProfileTaxonomyRuntime>();
        let builder = builder.data(DataLoader::new(
            ProfileSummaryLoader::new(db.clone())
                .with_social_graph_runtime(graph.clone())
                .with_taxonomy_runtime(taxonomy.clone()),
            tokio::spawn,
        ));
        let builder = if let Some(graph) = graph {
            builder.data(graph)
        } else {
            builder
        };
        if let Some(taxonomy) = taxonomy {
            builder.data(taxonomy)
        } else {
            builder
        }
    };

    tracing::debug!(
        factories = ?schema_codegen::MODULE_GRAPHQL_RUNTIME_DATA_FACTORIES,
        "Attaching manifest-declared GraphQL runtime data"
    );
    // INVARIANT: schema_codegen factories are generated from validated module manifests.
    let builder = schema_codegen::attach_module_graphql_data(builder, &graphql_runtime_inputs)
        .expect("manifest GraphQL runtime-data factory must materialize");
    let builder = if let Some(runtime) = graphql_runtime_inputs
        .shared_get::<crate::services::artifact_purge_recovery_host::ArtifactSettingsRecoveryRuntime>()
    {
        builder.data(runtime)
    } else {
        builder
    };
    let builder = if let Some(authority) = runtime_extensions
        .get::<rustok_rbac::graphql::RbacMutationAuthorityHandle>()
        .cloned()
    {
        builder.data(authority)
    } else {
        builder
    };
    let builder = builder
        .data(rustok_api::graphql::GraphqlReadAuthorityHandle(Arc::new(
            super::security::HostGraphqlReadAuthority,
        )))
        .data(graphql_runtime_inputs)
        .data(db)
        .data(event_bus)
        .data(transactional_event_bus)
        .data(static_module_registry_reader)
        .data(build_event_hub)
        .data(marketplace_catalog)
        .data(search_audience_registry)
        .data(runtime_extensions)
        .data(stop_handle)
        .data(rbac_role_writer);

    #[cfg(feature = "mod-flex")]
    let builder = builder.data(flex_runtime);

    let builder = if let Some(rbac_module_availability) = rbac_module_availability {
        builder.data(rbac_module_availability)
    } else {
        builder
    };

    let builder = if let Some(search_rate_limiter) = search_rate_limiter {
        builder
            .data(search_rate_limiter)
            .data(rustok_api::graphql::PublicSearchGuard(|ctx| {
                Box::pin(rustok_search::graphql::enforce_public_search_rate_limit(
                    ctx,
                ))
            }))
    } else {
        builder
    };

    #[cfg(feature = "mod-alloy")]
    let builder = if let Some(alloy_runtime) = alloy_runtime {
        let builder = builder.data(alloy_runtime);
        let builder = if let Some(governance) = alloy_release_governance {
            builder.data(governance)
        } else {
            builder
        };
        if let Some(source) = alloy_published_rhai_source {
            builder.data(source)
        } else {
            builder
        }
    } else {
        builder
    };

    #[cfg(all(
        feature = "mod-content",
        feature = "mod-blog",
        feature = "mod-forum",
        feature = "mod-comments"
    ))]
    let builder = if let Some(content_orchestration) = content_orchestration {
        builder.data(content_orchestration)
    } else {
        builder
    };

    #[cfg(all(
        feature = "mod-content",
        any(feature = "mod-blog", feature = "mod-forum")
    ))]
    let builder = if let Some(canonical_route_resolver) = canonical_route_resolver {
        builder.data(canonical_route_resolver)
    } else {
        builder
    };

    #[cfg(feature = "mod-media")]
    let builder = if let Some(storage) = storage {
        builder.data(storage)
    } else {
        builder
    };

    Ok(builder.finish())
}

#[cfg(test)]
mod backup_contract_tests {
    #[tokio::test]
    async fn core_schema_mounts_backup_and_denies_without_host_scope() {
        let schema = async_graphql::Schema::build(
            super::Query::default(),
            super::Mutation::default(),
            async_graphql::EmptySubscription,
        )
        .finish();
        for operation in [
            "{ backupOverview { captureAuthorized } }",
            r#"{ backupRestoreReview(archiveSha256:"invalid") { restoreAuthorized } }"#,
            r#"{ backupRecoveryStatus(operationId:"00000000-0000-0000-0000-000000000001") { servingAuthorized } }"#,
            "{ backupScheduleSettings { enrolledVaultIds } }",
            "{ backupManualCaptureSettings { vaultId } }",
            r#"{ backupManualCaptureStatus(requestId:"00000000-0000-0000-0000-000000000001") { state } }"#,
            r#"mutation { backupRequestCapture(input:{requestId:"00000000-0000-0000-0000-000000000001",vaultId:"00000000-0000-0000-0000-000000000002"}) { state } }"#,
            r#"mutation { backupCancelCapture(requestId:"00000000-0000-0000-0000-000000000001") { state } }"#,
            r#"mutation { backupChangeSchedule(input:{requestId:"00000000-0000-0000-0000-000000000001",expectedRevision:"0", enabled:false, firstDueEpoch:"1",intervalHours:24,vaultId:"00000000-0000-0000-0000-000000000002"}) { requestId } }"#,
        ] {
            let response = schema.execute(operation).await;
            assert_eq!(response.errors.len(), 1, "{response:?}");
            assert_eq!(
                response.errors[0]
                    .extensions
                    .as_ref()
                    .and_then(|ext| ext.get("code")),
                Some(&async_graphql::Value::String("PERMISSION_DENIED".into()))
            );
            assert_eq!(response.data, async_graphql::Value::Null);
        }
    }
}
