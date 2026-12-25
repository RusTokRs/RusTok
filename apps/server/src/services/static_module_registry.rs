use std::{collections::HashMap, fmt::Display, sync::Arc};

use async_trait::async_trait;
use rustok_api::StaticModuleRegistryView;
use rustok_core::ModuleRegistry;
use rustok_modules::{
    ModuleControlPlane, SharedStaticModuleRegistryReader, StaticModuleRegistryQuery,
    StaticModuleRegistryReader, StaticModuleRegistryReaderError,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::modules::ManifestManager;
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::server_runtime_context::ServerRuntimeContext;

/// Server host adapter for the canonical static module-registry projection.
///
/// It resolves all fields from one active composition before exposing the
/// browser-safe DTO to GraphQL or native Admin server functions.
#[derive(Clone)]
pub struct ServerStaticModuleRegistryReader {
    db: DatabaseConnection,
    registry: ModuleRegistry,
}

impl ServerStaticModuleRegistryReader {
    pub fn shared(
        runtime: ServerRuntimeContext,
        registry: ModuleRegistry,
    ) -> SharedStaticModuleRegistryReader {
        SharedStaticModuleRegistryReader(Arc::new(Self {
            db: runtime.db_clone(),
            registry,
        }))
    }
}

/// Returns the single server-composed static registry reader for this runtime.
///
/// GraphQL and Leptos use the exact same reader instance so host composition
/// cannot drift across their static registry transports.
pub fn static_module_registry_reader_from_context(
    runtime: &ServerRuntimeContext,
    registry: ModuleRegistry,
) -> SharedStaticModuleRegistryReader {
    if let Some(reader) = runtime.shared_get::<SharedStaticModuleRegistryReader>() {
        return reader;
    }

    let candidate = ServerStaticModuleRegistryReader::shared(runtime.clone(), registry);
    runtime.shared_get_or_insert(candidate)
}

#[async_trait]
impl StaticModuleRegistryReader for ServerStaticModuleRegistryReader {
    async fn list(
        &self,
        query: StaticModuleRegistryQuery,
    ) -> Result<Vec<StaticModuleRegistryView>, StaticModuleRegistryReaderError> {
        let manifest = PlatformCompositionService::active_manifest(&self.db)
            .await
            .map_err(|error| unavailable(query.tenant_id, "active composition", error))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)
            .map_err(|error| unavailable(query.tenant_id, "module policy co-requisites", error))?;
        let registry_modules = self.registry.list();
        if registry_modules.len()
            >= rustok_api::module_registry_contract::MODULE_INVENTORY_SCAN_LIMIT as usize
        {
            return Err(StaticModuleRegistryReaderError::Unavailable);
        }
        let lifecycle = ModuleControlPlane::new(self.db.clone())
            .lifecycle(&self.registry, manifest.settings.default_enabled.clone())
            .with_corequisites(co_requisites);
        let (policy, lifecycle_revisions) = lifecycle
            .static_registry_lifecycle_snapshot(
                query.tenant_id,
                registry_modules
                    .iter()
                    .map(|module| module.slug().to_string()),
            )
            .await
            .map_err(|error| unavailable(query.tenant_id, "tenant lifecycle snapshot", error))?;
        let enabled_modules = policy.into_enabled_modules();
        // Static module presentation comes from the active manifest and the
        // compiled registry, never from a federated marketplace response.
        let catalog_by_slug =
            tokio::task::spawn_blocking(move || ManifestManager::catalog_modules(&manifest))
                .await
                .map_err(|error| unavailable(query.tenant_id, "local catalog worker", error))?
                .map_err(|error| unavailable(query.tenant_id, "local catalog metadata", error))?
                .into_iter()
                .map(|entry| (entry.slug.clone(), entry))
                .collect::<HashMap<_, _>>();

        registry_modules
            .into_iter()
            .map(|module| {
                let lifecycle_snapshot =
                    lifecycle_revisions.get(module.slug()).ok_or_else(|| {
                        unavailable(
                            query.tenant_id,
                            "lifecycle revisions",
                            format!("missing static lifecycle revision for '{}'", module.slug()),
                        )
                    })?;
                let lifecycle_revision = browser_safe_lifecycle_revision(
                    lifecycle_snapshot.revision,
                )
                .inspect_err(|_error| {
                    tracing::error!(
                        tenant_id = %query.tenant_id,
                        module_slug = module.slug(),
                        "static module lifecycle revision is outside the browser-safe range"
                    );
                })?;
                let catalog_entry = catalog_by_slug.get(module.slug());

                Ok(StaticModuleRegistryView {
                    module_slug: module.slug().to_string(),
                    name: module.name().to_string(),
                    description: module.description().to_string(),
                    version: module.version().to_string(),
                    kind: if self.registry.is_core(module.slug()) {
                        "core".to_string()
                    } else {
                        "optional".to_string()
                    },
                    dependencies: module
                        .dependencies()
                        .iter()
                        .map(|dependency| dependency.to_string())
                        .collect(),
                    enabled: enabled_modules.contains(module.slug()),
                    lifecycle_revision,
                    ownership: catalog_entry
                        .map(|entry| entry.ownership.clone())
                        .unwrap_or_else(|| "third_party".to_string()),
                    trust_level: catalog_entry
                        .map(|entry| entry.trust_level.clone())
                        .unwrap_or_else(|| "unverified".to_string()),
                    has_admin_ui: catalog_entry.is_some_and(|entry| entry.has_admin_ui),
                    has_storefront_ui: catalog_entry.is_some_and(|entry| entry.has_storefront_ui),
                    ui_classification: catalog_entry
                        .map(|entry| entry.ui_classification.clone())
                        .unwrap_or_else(|| "no_ui".to_string()),
                    recommended_admin_surfaces: catalog_entry
                        .map(|entry| entry.recommended_admin_surfaces.clone())
                        .unwrap_or_default(),
                    showcase_admin_surfaces: catalog_entry
                        .map(|entry| entry.showcase_admin_surfaces.clone())
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
}

fn browser_safe_lifecycle_revision(revision: u64) -> Result<i64, StaticModuleRegistryReaderError> {
    i64::try_from(revision).map_err(|_| StaticModuleRegistryReaderError::Unavailable)
}

fn unavailable(
    tenant_id: Uuid,
    stage: &'static str,
    error: impl Display,
) -> StaticModuleRegistryReaderError {
    tracing::error!(
        %tenant_id,
        stage,
        error = %error,
        "failed to resolve the static module registry projection"
    );
    StaticModuleRegistryReaderError::Unavailable
}

#[cfg(test)]
pub(crate) use tests::assert_static_registry_does_not_depend_on_marketplace;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::modules::{CatalogManifestModule, ModulesManifest};
    use crate::services::marketplace_catalog::{
        MarketplaceCatalogProvider, MarketplaceCatalogQuery, MarketplaceCatalogService,
        SharedMarketplaceCatalogService,
    };
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CompiledForum;

    impl rustok_core::MigrationSource for CompiledForum {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            Vec::new()
        }
    }

    #[async_trait]
    impl rustok_core::RusToKModule for CompiledForum {
        fn slug(&self) -> &'static str {
            "forum"
        }
        fn name(&self) -> &'static str {
            "Compiled Forum"
        }
        fn description(&self) -> &'static str {
            "Compiled forum description"
        }
        fn version(&self) -> &'static str {
            "1.0.0"
        }
    }

    #[derive(Default)]
    struct UnavailableRemoteCatalog(Arc<AtomicUsize>);

    #[async_trait]
    impl MarketplaceCatalogProvider for UnavailableRemoteCatalog {
        fn provider_key(&self) -> &str {
            "unavailable-registry"
        }

        async fn list_modules(
            &self,
            _manifest: &ModulesManifest,
            _registry: &ModuleRegistry,
            _query: &MarketplaceCatalogQuery,
        ) -> anyhow::Result<Vec<CatalogManifestModule>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("external registry unavailable")
        }
    }

    pub(crate) async fn assert_static_registry_does_not_depend_on_marketplace() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        // Only composition and static lifecycle storage are present. In particular
        // there are no registry publication or translation tables.
        db.execute_unprepared(
            "CREATE TABLE platform_state (
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, manifest_json TEXT NOT NULL,
                manifest_hash TEXT NOT NULL, updated_by TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL);
             CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants;
             CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL,
                 enabled BOOLEAN, settings TEXT NOT NULL, PRIMARY KEY (tenant_id, module_slug));
             CREATE TABLE module_static_tenant_lifecycle (
                 tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, revision INTEGER NOT NULL,
                 active_idempotency_key BLOB, active_claimed_at TEXT,
                 PRIMARY KEY (tenant_id, module_slug));",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        for sql in [
            "INSERT INTO tenants (id) VALUES (?1)",
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'forum', TRUE, '{}')",
            "INSERT INTO module_static_tenant_lifecycle (tenant_id, module_slug, revision) VALUES (?1, 'forum', 7)",
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                [tenant_id.into()],
            ))
            .await
            .unwrap();
        }
        let manifest =
            PlatformCompositionService::manifest_snapshot_json(&ModulesManifest::default())
                .unwrap();
        ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(&manifest, "test-bootstrap")
            .await
            .unwrap();

        let runtime = ServerRuntimeContext::new(db, Default::default());
        let provider = UnavailableRemoteCatalog::default();
        let remote_requests = provider.0.clone();
        runtime.shared_insert(SharedMarketplaceCatalogService(Arc::new(
            MarketplaceCatalogService::new(vec![Arc::new(provider)]),
        )));
        let registry = ModuleRegistry::new().register(CompiledForum);
        let reader = static_module_registry_reader_from_context(&runtime, registry);
        let rows = reader
            .0
            .list(StaticModuleRegistryQuery {
                tenant_id,
                preferred_locale: "ru".into(),
                fallback_locale: "en".into(),
            })
            .await
            .unwrap();
        assert_eq!(remote_requests.load(Ordering::SeqCst), 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].module_slug, "forum");
        assert_eq!(rows[0].name, "Compiled Forum");
        assert_eq!(rows[0].ownership, "first_party");
        assert!(rows[0].has_admin_ui);
        assert!(rows[0].enabled);
        assert_eq!(rows[0].lifecycle_revision, 7);
    }

    #[test]
    fn published_static_registry_reader_does_not_keep_runtime_alive() {
        let runtime = ServerRuntimeContext::new(DatabaseConnection::default(), Default::default());
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        runtime.shared_insert(marker);
        let reader = static_module_registry_reader_from_context(&runtime, ModuleRegistry::new());
        let repeated = static_module_registry_reader_from_context(&runtime, ModuleRegistry::new());
        assert!(Arc::ptr_eq(&reader.0, &repeated.0));

        drop(runtime);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn lifecycle_revision_must_fit_the_browser_safe_range() {
        assert_eq!(browser_safe_lifecycle_revision(0), Ok(0));
        assert_eq!(
            browser_safe_lifecycle_revision(i64::MAX as u64 + 1),
            Err(StaticModuleRegistryReaderError::Unavailable)
        );
    }
}
