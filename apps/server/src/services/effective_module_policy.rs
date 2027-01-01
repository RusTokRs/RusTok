use crate::modules::ManifestManager;
use crate::services::platform_composition::{PlatformCompositionError, PlatformCompositionService};
use async_trait::async_trait;
use rustok_api::ModuleEffectivePolicyView;
use rustok_api::module_policy::ModuleDocumentPolicyProjection;
use rustok_core::ModuleRegistry;
use rustok_modules::{
    EffectivePolicyCacheIdentity, ModuleControlPlane, ModuleEffectivePolicy,
    ModuleEffectivePolicyCache, ModuleEffectivePolicyMaintenanceInput, ModuleEffectivePolicyReader,
    ModuleEffectivePolicyReaderError, ModuleLifecycleDbWriterError,
    ModulePolicyRevisionCursorState, SharedModuleEffectivePolicyReader,
    SharedStaticModuleLifecycleReader, StaticModuleLifecycleReader,
    StaticModuleLifecycleReaderError, TenantModuleOverrideSnapshot,
};
use sea_orm::{DatabaseConnection, DbErr};
use std::{collections::BTreeMap, future::Future, sync::Arc};

#[derive(Clone, Debug)]
pub struct EffectiveModulePolicySnapshot {
    pub policy: ModuleEffectivePolicy,
    pub cache_identity: EffectivePolicyCacheIdentity,
    pub default_enabled_modules: Vec<String>,
}

/// Coherent optimistic owner observation. The lifecycle cursor is optional
/// only for tenants that have not yet issued a lifecycle revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModulePolicyAuthorityRevision {
    pub composition_revision: i64,
    pub composition_hash: String,
    pub lifecycle_cursor: Option<ModulePolicyRevisionCursorState>,
    pub static_intent_generation: u64,
}

/// The Search adapters must use the same serving decision as GraphQL/native
/// module admission, not the tenant's stored override (which omits defaults,
/// dependencies and maintenance). The composed reader is uncached.
#[cfg(any(test, feature = "mod-blog", feature = "mod-forum"))]
pub(super) async fn search_module_is_enabled(
    reader: &SharedModuleEffectivePolicyReader,
    tenant_id: uuid::Uuid,
    module_slug: &str,
) -> Result<bool, ModuleEffectivePolicyReaderError> {
    if tenant_id.is_nil() {
        return Err(ModuleEffectivePolicyReaderError::Unavailable);
    }
    let view = reader.0.resolve(tenant_id).await?;
    Ok(view
        .decisions
        .iter()
        .any(|decision| decision.module_slug == module_slug && decision.enabled))
}

pub struct EffectiveModulePolicyService;

/// Server host adapter for the owner-issued effective-policy view.
///
/// This is shared with Leptos native functions so they receive the same
/// active-composition inputs as GraphQL rather than rebuilding availability
/// from a partial manifest projection.
#[derive(Clone)]
pub struct ServerEffectiveModulePolicyReader {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    cache: Option<ModuleEffectivePolicyCache>,
}

impl ServerEffectiveModulePolicyReader {
    /// Uncached authority read for request access gates. A missing serving
    /// composition is an error, never a request to bootstrap from disk.
    pub fn shared(
        db: DatabaseConnection,
        registry: ModuleRegistry,
    ) -> SharedModuleEffectivePolicyReader {
        SharedModuleEffectivePolicyReader(Arc::new(Self {
            db,
            registry,
            cache: None,
        }))
    }

    pub fn shared_cached(
        db: DatabaseConnection,
        registry: ModuleRegistry,
        cache: ModuleEffectivePolicyCache,
    ) -> SharedModuleEffectivePolicyReader {
        SharedModuleEffectivePolicyReader(Arc::new(Self {
            db,
            registry,
            cache: Some(cache),
        }))
    }
}

#[async_trait]
impl ModuleEffectivePolicyReader for ServerEffectiveModulePolicyReader {
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        let result = if let Some(cache) = &self.cache {
            EffectiveModulePolicyService::resolve_cached(&self.db, &self.registry, tenant_id, cache)
                .await
                .map(Into::into)
        } else {
            EffectiveModulePolicyService::resolve_authority_snapshot(
                &self.db,
                &self.registry,
                tenant_id,
                false,
            )
            .await
            .map(|(_, snapshot)| snapshot.policy.into())
        };
        result.map_err(|error| {
            tracing::error!(
                tenant_id = %tenant_id,
                error = %error,
                "failed to resolve the owner-issued effective module policy"
            );
            ModuleEffectivePolicyReaderError::Unavailable
        })
    }

    async fn resolve_document_policy(
        &self,
        tenant_id: uuid::Uuid,
        nonce: &str,
    ) -> Result<ModuleDocumentPolicyProjection, ModuleEffectivePolicyReaderError> {
        if tenant_id.is_nil() || !ModuleDocumentPolicyProjection::valid_nonce(nonce) {
            return Err(ModuleEffectivePolicyReaderError::Unavailable);
        }
        // Never use the TTL cache here, even on an adapter composed with one.
        let (revision, snapshot) = EffectiveModulePolicyService::resolve_authority_snapshot(
            &self.db,
            &self.registry,
            tenant_id,
            false,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%tenant_id, %error, "document module policy observation unavailable");
            ModuleEffectivePolicyReaderError::Unavailable
        })?;
        let continuity = serde_json::to_vec(&(
            revision.composition_revision,
            &revision.composition_hash,
            revision
                .lifecycle_cursor
                .as_ref()
                .map(|cursor| (&cursor.current_revision, cursor.current_sequence)),
            revision.static_intent_generation,
        ))
        .map_err(|_| ModuleEffectivePolicyReaderError::Unavailable)?;
        ModuleDocumentPolicyProjection::from_owner_observation(
            tenant_id,
            nonce,
            &snapshot.policy.into(),
            &continuity,
        )
        .ok_or(ModuleEffectivePolicyReaderError::Unavailable)
    }
}

/// Server adapter for active-composition-aware static lifecycle reads.
///
/// Native Admin functions use this port instead of deserializing the durable
/// composition manifest to obtain lifecycle defaults or revisions.
#[derive(Clone)]
pub struct ServerStaticModuleLifecycleReader {
    db: DatabaseConnection,
    registry: ModuleRegistry,
}

impl ServerStaticModuleLifecycleReader {
    pub fn shared(
        db: DatabaseConnection,
        registry: ModuleRegistry,
    ) -> SharedStaticModuleLifecycleReader {
        SharedStaticModuleLifecycleReader(Arc::new(Self { db, registry }))
    }
}

#[async_trait]
impl StaticModuleLifecycleReader for ServerStaticModuleLifecycleReader {
    async fn static_tenant_module_views(
        &self,
        tenant_id: uuid::Uuid,
        limit: u32,
    ) -> Result<Vec<rustok_api::StaticTenantModuleView>, StaticModuleLifecycleReaderError> {
        EffectiveModulePolicyService::static_tenant_module_views(
            &self.db,
            &self.registry,
            tenant_id,
            limit,
        )
        .await
        .map_err(|error| {
            tracing::error!(
                tenant_id = %tenant_id,
                error = %error,
                "failed to resolve the static tenant lifecycle projection"
            );
            StaticModuleLifecycleReaderError::Unavailable
        })
    }

    async fn static_lifecycle_revisions(
        &self,
        tenant_id: uuid::Uuid,
        module_slugs: Vec<String>,
    ) -> Result<BTreeMap<String, i64>, StaticModuleLifecycleReaderError> {
        let snapshots = EffectiveModulePolicyService::static_lifecycle_snapshots(
            &self.db,
            &self.registry,
            tenant_id,
            module_slugs,
        )
        .await
        .map_err(|error| {
            tracing::error!(
                tenant_id = %tenant_id,
                error = %error,
                "failed to resolve static module lifecycle revisions"
            );
            StaticModuleLifecycleReaderError::Unavailable
        })?;

        project_static_lifecycle_revisions(snapshots).inspect_err(|_error| {
            tracing::error!(
                tenant_id = %tenant_id,
                "static module lifecycle revision is outside the browser-safe range"
            );
        })
    }
}

fn project_static_lifecycle_revisions(
    snapshots: BTreeMap<String, rustok_modules::StaticTenantLifecycleSnapshot>,
) -> Result<BTreeMap<String, i64>, StaticModuleLifecycleReaderError> {
    snapshots
        .into_values()
        .map(|snapshot| {
            let revision = i64::try_from(snapshot.revision)
                .map_err(|_| StaticModuleLifecycleReaderError::Unavailable)?;
            Ok((snapshot.module_slug, revision))
        })
        .collect()
}

/// Shared transaction-bound static module admission. The caller must acquire
/// earlier tenant/credential fences first and retain this transaction through
/// its domain write and outbox commit. No bootstrap, cache or pool read here.
pub(super) async fn lock_static_module_policy_in_transaction(
    db: &DatabaseConnection,
    tx: &sea_orm::DatabaseTransaction,
    registry: &ModuleRegistry,
    tenant_id: uuid::Uuid,
) -> crate::error::Result<(i64, ModuleEffectivePolicy, ModulePolicyRevisionCursorState)> {
    let (snapshot, policy, state) =
        lock_static_module_policy_snapshot_in_transaction(db, tx, registry, tenant_id).await?;
    Ok((snapshot.revision, policy, state))
}

async fn lock_static_module_policy_snapshot_in_transaction(
    db: &DatabaseConnection,
    tx: &sea_orm::DatabaseTransaction,
    registry: &ModuleRegistry,
    tenant_id: uuid::Uuid,
) -> crate::error::Result<(
    super::platform_composition::PlatformCompositionSnapshot,
    ModuleEffectivePolicy,
    ModulePolicyRevisionCursorState,
)> {
    use crate::error::Error;

    ModuleControlPlane::new(db.clone())
        .policy_revision_consumer()
        .lock_active_static_policy_in_transaction(
            tx,
            tenant_id,
            registry,
            resolve_locked_static_policy_inputs,
        )
        .await
        .map_err(|error| Error::Message(format!("module policy lock failed: {error}")))
}

fn resolve_locked_static_policy_inputs(
    owner_snapshot: rustok_modules::ModuleCompositionSnapshot,
) -> Result<
    (
        super::platform_composition::PlatformCompositionSnapshot,
        Vec<String>,
        Vec<rustok_modules::ModuleEffectivePolicyCoRequisite>,
    ),
    ModuleLifecycleDbWriterError,
> {
    let snapshot = super::platform_composition::PlatformCompositionService::snapshot_from_owner(
        owner_snapshot,
    )
    .map_err(|error| ModuleLifecycleDbWriterError::Configuration(error.to_string()))?;
    let defaults = snapshot.manifest.settings.default_enabled.clone();
    let corequisites =
        crate::modules::ManifestManager::module_policy_corequisites(&snapshot.manifest)
            .map_err(|error| ModuleLifecycleDbWriterError::Configuration(error.to_string()))?
            .into_iter()
            .flat_map(|(module_slug, required_modules)| {
                required_modules.into_iter().map(
                    move |(required_module_slug, version_requirement)| {
                        rustok_modules::ModuleEffectivePolicyCoRequisite {
                            module_slug: module_slug.clone(),
                            required_module_slug,
                            version_requirement,
                        }
                    },
                )
            })
            .collect();
    Ok((snapshot, defaults, corequisites))
}

/// Begin a Flex owner transaction with the tenant-parent fence only.
/// Callers must acquire any earlier owner identity fences and then call
/// `admit_flex_write_in_transaction` before reading or mutating Flex data.
#[cfg(any(feature = "mod-flex", test))]
pub(super) async fn begin_flex_write_tenant(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    exclusive_tenant: bool,
) -> Result<sea_orm::DatabaseTransaction, rustok_core::field_schema::FlexError> {
    use rustok_core::field_schema::FlexError;
    use sea_orm::{
        ColumnTrait, DbBackend, EntityTrait, IsolationLevel, QueryFilter, QuerySelect,
        TransactionTrait,
    };

    // A waiter must see a committed disable after acquiring the lifecycle
    // cursor. SQLite reserves the writer through the tenant owner helper.
    let txn = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await
        }
        DbBackend::Sqlite => db.begin().await,
        _ => return Err(FlexError::Database("Unsupported Flex write backend".into())),
    }
    .map_err(|error| FlexError::Database(error.to_string()))?;

    // Definition create paths need the strongest tenant lock for count
    // admission; acquire it before any composition or lifecycle lock.
    let active = if exclusive_tenant && db.get_database_backend() == DbBackend::Postgres {
        crate::models::tenants::Entity::find_by_id(tenant_id)
            .filter(crate::models::tenants::Column::IsActive.eq(true))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .is_some()
    } else {
        rustok_auth::lock_active_auth_tenant(&txn, tenant_id)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
    };
    if !active {
        txn.rollback()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        return Err(FlexError::Database(
            "Flex write tenant is unavailable".into(),
        ));
    }
    Ok(txn)
}

/// The canonical Flex and optional donor decision, held through the caller's
/// owner transaction. Never call this before required tenant/identity locks.
#[cfg(any(feature = "mod-flex", test))]
pub(super) async fn admit_flex_write_in_transaction(
    db: &DatabaseConnection,
    txn: &sea_orm::DatabaseTransaction,
    registry: &ModuleRegistry,
    tenant_id: uuid::Uuid,
    donor_module: Option<&str>,
) -> Result<(), rustok_core::field_schema::FlexError> {
    use rustok_core::field_schema::FlexError;

    let (_, policy, _) = lock_static_module_policy_in_transaction(db, txn, registry, tenant_id)
        .await
        .map_err(|error| {
            tracing::warn!(tenant_id = %tenant_id, error = %error, "Flex write policy unavailable");
            FlexError::Database("Flex write policy is unavailable".into())
        })?;
    if !policy.decision("flex").enabled
        || donor_module.is_some_and(|slug| !policy.decision(slug).enabled)
    {
        return Err(FlexError::Database(
            "Flex write denied by current module policy".into(),
        ));
    }
    Ok(())
}

/// Begin an owner transaction admitted against current static Flex/donor
/// policy. Tenant parent -> composition -> lifecycle cursor -> domain rows.
/// The Auth user donor instead acquires its identity fence between the tenant
/// and policy phases, preserving Auth's existing user-before-policy order.
#[cfg(any(feature = "mod-flex", test))]
pub(super) async fn begin_governed_flex_write(
    db: &DatabaseConnection,
    registry: &ModuleRegistry,
    tenant_id: uuid::Uuid,
    donor_module: Option<&str>,
    exclusive_tenant: bool,
) -> Result<sea_orm::DatabaseTransaction, rustok_core::field_schema::FlexError> {
    use rustok_core::field_schema::FlexError;

    let txn = begin_flex_write_tenant(db, tenant_id, exclusive_tenant).await?;
    match admit_flex_write_in_transaction(db, &txn, registry, tenant_id, donor_module).await {
        Ok(()) => Ok(txn),
        Err(error) => {
            txn.rollback().await.map_err(|rollback| {
                FlexError::Database(format!(
                    "{error}; Flex admission rollback failed: {rollback}"
                ))
            })?;
            Err(error)
        }
    }
}

#[cfg(feature = "mod-blog")]
pub(crate) fn blog_scheduled_publish_admission(
    db: DatabaseConnection,
    registry: ModuleRegistry,
) -> rustok_blog::services::SharedScheduledPublishAdmission {
    rustok_distribution::blog_scheduled_publish_admission(db, registry, |snapshot| {
        let (_, defaults, corequisites) = resolve_locked_static_policy_inputs(snapshot)?;
        Ok((defaults, corequisites))
    })
}

/// Product executes this adapter on its own receipt-bound mutation transaction.
#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
pub(crate) struct ProductFlexWriteAdmission {
    registry: ModuleRegistry,
}

#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
impl ProductFlexWriteAdmission {
    pub(crate) fn shared(
        registry: ModuleRegistry,
    ) -> Arc<dyn rustok_product::services::catalog::ProductAttachedValuesWriteAdmission> {
        Arc::new(Self { registry })
    }
}

#[cfg(all(feature = "mod-product", feature = "mod-flex"))]
#[async_trait]
impl rustok_product::services::catalog::ProductAttachedValuesWriteAdmission
    for ProductFlexWriteAdmission
{
    async fn admit_in_transaction(
        &self,
        db: &DatabaseConnection,
        transaction: &sea_orm::DatabaseTransaction,
        tenant_id: uuid::Uuid,
        authoring_locale: Option<&str>,
    ) -> Result<(), rustok_api::PortError> {
        use rustok_api::PortError;

        let unavailable = |error: &dyn std::fmt::Display| {
            tracing::warn!(%tenant_id, %error, "Product Flex write admission unavailable");
            PortError::unavailable(
                "product.attached_values_policy_unavailable",
                "Product custom field write policy is unavailable",
            )
        };
        let denied = || {
            PortError::forbidden(
                "product.attached_values_module_disabled",
                "Product custom fields are not enabled for this tenant",
            )
        };
        if !rustok_auth::lock_active_auth_tenant(transaction, tenant_id)
            .await
            .map_err(|error| unavailable(&error))?
        {
            return Err(denied());
        }
        let (snapshot, policy, _) = lock_static_module_policy_snapshot_in_transaction(
            db,
            transaction,
            &self.registry,
            tenant_id,
        )
        .await
        .map_err(|error| unavailable(&error))?;
        // A retained override and a stale process registry do not confer deployment membership.
        if ["flex", "product"].into_iter().any(|slug| {
            !snapshot.manifest.modules.contains_key(slug) || !policy.decision(slug).enabled
        }) {
            return Err(denied());
        }
        if let Some(locale) = authoring_locale {
            flex_ports::validate_exact_attached_locale(locale)?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "mod-product", feature = "mod-flex"))]
#[tokio::test]
async fn product_flex_write_admission_checks_both_live_module_decisions() {
    use crate::models::{_entities::tenant_modules, tenants};
    use rustok_api::PortErrorKind;
    use rustok_migrations::SqliteTestMigrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set, TransactionTrait};

    // This test exercises static policy admission, not the co-requisite
    // providers' persistence. Keep their real package identity/dependency
    // declarations even in the mod-product-only compilation profile.
    struct PolicyModule {
        slug: &'static str,
        dependencies: &'static [&'static str],
    }
    impl rustok_core::MigrationSource for PolicyModule {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            vec![]
        }
    }
    #[async_trait]
    impl rustok_core::RusToKModule for PolicyModule {
        fn slug(&self) -> &'static str {
            self.slug
        }
        fn name(&self) -> &'static str {
            self.slug
        }
        fn description(&self) -> &'static str {
            "Static policy fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
        fn dependencies(&self) -> &[&'static str] {
            self.dependencies
        }
    }

    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let tenant = tenants::ActiveModel::new("Product Flex", "product-flex")
        .insert(&db)
        .await
        .unwrap();
    let registry = ModuleRegistry::new()
        .register(flex::FlexModule)
        .register(rustok_events_module::EventsModule)
        .register(rustok_taxonomy::TaxonomyModule)
        .register(rustok_product::ProductModule)
        .register(PolicyModule {
            slug: "region",
            dependencies: &[],
        })
        .register(PolicyModule {
            slug: "pricing",
            dependencies: &["product", "region"],
        })
        .register(PolicyModule {
            slug: "inventory",
            dependencies: &["events", "product"],
        });
    let admission = ProductFlexWriteAdmission::shared(registry.clone());

    let txn = db.begin().await.unwrap();
    assert_eq!(
        admission
            .admit_in_transaction(&db, &txn, tenant.id, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    txn.rollback().await.unwrap();

    let mut manifest: crate::modules::ModulesManifest =
        toml::from_str(include_str!("../../../../modules.toml")).unwrap();
    manifest.modules.retain(|slug, _| {
        matches!(
            slug.as_str(),
            "flex" | "taxonomy" | "events" | "product" | "region" | "pricing" | "inventory"
        )
    });
    manifest.settings.default_enabled = [
        "flex",
        "taxonomy",
        "product",
        "region",
        "pricing",
        "inventory",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let snapshot = PlatformCompositionService::manifest_snapshot_json(&manifest).unwrap();
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "product-flex-test")
        .await
        .unwrap();

    let txn = db.begin().await.unwrap();
    let (_, policy, _) =
        lock_static_module_policy_snapshot_in_transaction(&db, &txn, &registry, tenant.id)
            .await
            .expect("valid Product policy fixture with co-requisites");
    assert!(policy.decision("product").enabled);
    txn.rollback().await.unwrap();
    let txn = db.begin().await.unwrap();
    admission
        .admit_in_transaction(&db, &txn, tenant.id, Some("sr-Latn-RS"))
        .await
        .unwrap();
    assert_eq!(
        admission
            .admit_in_transaction(&db, &txn, tenant.id, Some("und"))
            .await
            .unwrap_err()
            .code,
        "flex.attached_locale_invalid"
    );
    txn.rollback().await.unwrap();

    for slug in ["flex", "product"] {
        let txn = db.begin().await.unwrap();
        admission
            .admit_in_transaction(&db, &txn, tenant.id, None)
            .await
            .unwrap();
        txn.rollback().await.unwrap();
        let now = chrono::Utc::now();
        let disabled = tenant_modules::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            module_slug: Set(slug.into()),
            allowed: sea_orm::NotSet,
            enabled: Set(Some(false)),
            settings: Set(serde_json::json!({})),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let txn = db.begin().await.unwrap();
        assert_eq!(
            admission
                .admit_in_transaction(&db, &txn, tenant.id, None)
                .await
                .unwrap_err()
                .code,
            "product.attached_values_module_disabled"
        );
        txn.rollback().await.unwrap();
        tenant_modules::Entity::delete_by_id(disabled.id)
            .exec(&db)
            .await
            .unwrap();
    }
    let txn = db.begin().await.unwrap();
    admission
        .admit_in_transaction(&db, &txn, tenant.id, None)
        .await
        .unwrap();
    txn.rollback().await.unwrap();
}

impl EffectiveModulePolicyService {
    pub async fn resolve_snapshot(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
    ) -> Result<EffectiveModulePolicySnapshot, PlatformCompositionError> {
        let composition = PlatformCompositionService::active_snapshot(db).await?;
        Self::resolve_snapshot_from_composition(db, registry, tenant_id, composition).await
    }

    /// Retain the composition revision that actually supplied the policy
    /// inputs. Revalidation must not recreate a missing active composition.
    pub(super) async fn resolve_authority_snapshot(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        initialize: bool,
    ) -> Result<
        (ModulePolicyAuthorityRevision, EffectiveModulePolicySnapshot),
        PlatformCompositionError,
    > {
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let composition = if initialize {
            PlatformCompositionService::active_snapshot(db).await?
        } else {
            PlatformCompositionService::snapshot_from_owner(owner.active_snapshot().await?)?
        };
        let cursor_owner = ModuleControlPlane::new(db.clone()).policy_revision_consumer();
        let observe_cursor = || async {
            cursor_owner
                .observe_lifecycle_cursor(tenant_id)
                .await
                .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))
        };
        let observe_intent = || async {
            cursor_owner
                .observe_static_intent_generation(tenant_id)
                .await
                .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))
        };
        let revision = ModulePolicyAuthorityRevision {
            composition_revision: composition.revision,
            composition_hash: composition.manifest_hash.clone(),
            lifecycle_cursor: observe_cursor().await?,
            static_intent_generation: observe_intent().await?,
        };
        let snapshot =
            Self::resolve_snapshot_from_composition(db, registry, tenant_id, composition).await?;
        // Bracket the policy evaluation with both owner observations. Do not
        // attach a newer generation to older overrides or manifest inputs.
        let live_intent = observe_intent().await?;
        let live_cursor = observe_cursor().await?;
        let live_composition = owner.active_snapshot().await?;
        if live_intent != revision.static_intent_generation
            || live_cursor != revision.lifecycle_cursor
            || live_composition.revision != revision.composition_revision
            || live_composition.manifest_hash != revision.composition_hash
        {
            return Err(PlatformCompositionError::EffectivePolicy(
                "module policy authority changed during observation".to_string(),
            ));
        }
        Ok((revision, snapshot))
    }

    async fn resolve_snapshot_from_composition(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        composition: super::platform_composition::PlatformCompositionSnapshot,
    ) -> Result<EffectiveModulePolicySnapshot, PlatformCompositionError> {
        let manifest = composition.manifest;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        let default_enabled_modules = manifest.settings.default_enabled;
        let policy = ModuleControlPlane::new(db.clone())
            .lifecycle(registry, default_enabled_modules.clone())
            .with_corequisites(co_requisites)
            .effective_policy(tenant_id)
            .await
            .map_err(map_effective_policy_error)?;
        let cache_identity = policy
            .cache_identity(tenant_id)
            .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))?;
        Ok(EffectiveModulePolicySnapshot {
            policy,
            cache_identity,
            default_enabled_modules,
        })
    }

    pub async fn resolve(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicy, PlatformCompositionError> {
        Self::resolve_snapshot(db, registry, tenant_id)
            .await
            .map(|snapshot| snapshot.policy)
    }

    /// Uncached artifact-serving policy. Keep the static authorization
    /// projection independent from sandbox availability; both use the active
    /// manifest and the same Modules owner policy evaluator.
    pub(crate) async fn resolve_artifact_serving(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        supported_payload_kinds: &[rustok_modules::ArtifactPayloadKind],
        maintenance: ModuleEffectivePolicyMaintenanceInput,
    ) -> Result<
        (
            ModuleEffectivePolicy,
            rustok_modules::ModuleCompositionIdentity,
        ),
        PlatformCompositionError,
    > {
        let owner_snapshot = PlatformCompositionService::active_owner_snapshot(db).await?;
        let composition = owner_snapshot.identity();
        let manifest = PlatformCompositionService::snapshot_from_owner(owner_snapshot)?.manifest;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        let policy = ModuleControlPlane::new(db.clone())
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites)
            .artifact_serving_policy_for_context(
                tenant_id,
                supported_payload_kinds,
                Some(maintenance),
            )
            .await
            .map_err(map_effective_policy_error)?;
        Ok((policy, composition))
    }

    /// Returns the redacted operator projection of the exact owner decision.
    pub async fn resolve_view(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicyView, PlatformCompositionError> {
        Self::resolve(db, registry, tenant_id).await.map(Into::into)
    }

    pub async fn resolve_enabled(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
    ) -> Result<std::collections::HashSet<String>, PlatformCompositionError> {
        Self::resolve(db, registry, tenant_id)
            .await
            .map(ModuleEffectivePolicy::into_enabled_modules)
    }

    /// Resolves only the policy through the locally invalidated TTL cache.
    /// Callers needing defaults must use `resolve_snapshot`, not combine a
    /// cached policy with a separately read manifest. A cached hit has no
    /// independently verified current owner revision; this is not a
    /// transactional or distributed freshness check.
    pub async fn resolve_cached(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        cache: &ModuleEffectivePolicyCache,
    ) -> Result<ModuleEffectivePolicy, PlatformCompositionError> {
        resolve_policy_with_cache(tenant_id, cache, || Self::resolve(db, registry, tenant_id)).await
    }

    /// Explicitly invalidates the cached policy for a tenant.
    pub fn invalidate_tenant(cache: &ModuleEffectivePolicyCache, tenant_id: uuid::Uuid) -> bool {
        cache.invalidate_tenant(tenant_id)
    }

    pub async fn list_enabled(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
    ) -> Result<Vec<String>, PlatformCompositionError> {
        let mut modules = Self::resolve_enabled(db, registry, tenant_id)
            .await?
            .into_iter()
            .collect::<Vec<_>>();
        modules.sort();
        Ok(modules)
    }

    pub async fn tenant_override_snapshots(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        limit: u32,
    ) -> Result<Vec<TenantModuleOverrideSnapshot>, PlatformCompositionError> {
        let manifest = PlatformCompositionService::active_manifest(db).await?;
        ModuleControlPlane::new(db.clone())
            .lifecycle(registry, manifest.settings.default_enabled)
            .tenant_override_snapshots(tenant_id, limit)
            .await
            .map_err(map_effective_policy_error)
    }

    /// Returns the owner-issued static lifecycle projection instead of making
    /// GraphQL reconstruct a response from override and aggregate tables.
    pub async fn static_tenant_module_views(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        limit: u32,
    ) -> Result<Vec<rustok_api::StaticTenantModuleView>, PlatformCompositionError> {
        let manifest = PlatformCompositionService::active_manifest(db).await?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        let installed_module_slugs = manifest.modules.into_keys().collect();
        ModuleControlPlane::new(db.clone())
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites)
            .static_tenant_module_views(tenant_id, limit, &installed_module_slugs)
            .await
            .map_err(map_effective_policy_error)
    }

    /// Returns owner-issued static lifecycle revisions for the compiled
    /// registry in one query. The read leaves inherited/default state
    /// unmaterialized and reports revision zero for it.
    pub async fn static_lifecycle_snapshots(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        module_slugs: impl IntoIterator<Item = String>,
    ) -> Result<
        BTreeMap<String, rustok_modules::StaticTenantLifecycleSnapshot>,
        PlatformCompositionError,
    > {
        let manifest = PlatformCompositionService::active_manifest(db).await?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        ModuleControlPlane::new(db.clone())
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites)
            .static_lifecycle_snapshots(tenant_id, module_slugs)
            .await
            .map_err(map_effective_policy_error)
    }

    pub async fn is_enabled(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        module_slug: &str,
    ) -> Result<bool, PlatformCompositionError> {
        Ok(Self::resolve_enabled(db, registry, tenant_id)
            .await?
            .contains(module_slug))
    }

    pub async fn is_enabled_cached(
        db: &DatabaseConnection,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        module_slug: &str,
        cache: &ModuleEffectivePolicyCache,
    ) -> Result<bool, PlatformCompositionError> {
        Ok(Self::resolve_cached(db, registry, tenant_id, cache)
            .await?
            .contains(module_slug))
    }
}

// Keeping the loader injectable makes the invalidation/retry behavior testable
// without a database; production supplies the canonical owner resolve above.
async fn resolve_policy_with_cache<F, Fut>(
    tenant_id: uuid::Uuid,
    cache: &ModuleEffectivePolicyCache,
    mut load: F,
) -> Result<ModuleEffectivePolicy, PlatformCompositionError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<ModuleEffectivePolicy, PlatformCompositionError>>,
{
    // Avoid an unbounded loop if invalidations or competing fills are busy.
    for _ in 0..3 {
        let stamp = cache
            .begin_read()
            .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))?;
        if let Some((policy, _identity)) = cache.get_latest(tenant_id) {
            let current = cache
                .is_current_hit(&stamp, tenant_id, &policy)
                .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))?;
            if current {
                return Ok(policy);
            }
            continue;
        }
        let policy = load().await?;
        let inserted = cache
            .insert_if_current(&stamp, tenant_id, policy.clone())
            .map_err(|error| PlatformCompositionError::EffectivePolicy(error.to_string()))?;
        if inserted {
            return Ok(policy);
        }
    }
    Err(PlatformCompositionError::EffectivePolicy(
        "effective policy changed during resolution; retry".to_string(),
    ))
}

fn map_effective_policy_error(error: ModuleLifecycleDbWriterError) -> PlatformCompositionError {
    match error {
        ModuleLifecycleDbWriterError::Definition(error) => {
            PlatformCompositionError::Definition(error)
        }
        ModuleLifecycleDbWriterError::Database(error) => {
            PlatformCompositionError::Database(DbErr::Custom(error))
        }
        error => PlatformCompositionError::EffectivePolicy(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_modules::StaticTenantLifecycleSnapshot;
    use std::cell::Cell;

    #[cfg(feature = "mod-blog")]
    #[tokio::test]
    async fn blog_scheduled_admission_uses_the_locked_serving_composition() {
        use crate::models::{_entities::tenant_modules, tenants};
        use rustok_blog::BlogError;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Set, Statement, TransactionTrait};

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Blog admission", "blog-admission")
            .insert(&db)
            .await
            .unwrap();
        let registry = ModuleRegistry::new()
            .register(rustok_events_module::EventsModule)
            .register(rustok_channel::ChannelModule)
            .register(rustok_content::ContentModule)
            .register(rustok_taxonomy::TaxonomyModule)
            .register(rustok_blog::BlogModule);
        let storage = rustok_api::StorageScope::try_from(tenant.id).unwrap();
        let admission = blog_scheduled_publish_admission(db.clone(), registry);
        let mut manifest: crate::modules::ModulesManifest =
            toml::from_str(include_str!("../../../../modules.toml")).unwrap();
        let selected = ["events", "channel", "content", "taxonomy", "blog"];
        manifest
            .modules
            .retain(|slug, _| selected.contains(&slug.as_str()));
        manifest.settings.default_enabled = selected.into_iter().map(str::to_string).collect();

        let txn = db.begin().await.unwrap();
        assert!(matches!(
            admission.0.admit(&txn, storage).await,
            Err(BlogError::Invariant(_))
        ));
        txn.rollback().await.unwrap();

        let composition = ModuleControlPlane::new(db.clone()).composition();
        composition
            .ensure_active_snapshot(
                &PlatformCompositionService::manifest_snapshot_json(&manifest).unwrap(),
                "scheduled-blog-test",
            )
            .await
            .unwrap();

        let txn = db.begin().await.unwrap();
        admission.0.admit(&txn, storage).await.unwrap();
        txn.rollback().await.unwrap();
        assert!(
            ModuleControlPlane::new(db.clone())
                .policy_revision_consumer()
                .observe_lifecycle_cursor(tenant.id)
                .await
                .unwrap()
                .is_none()
        );

        let mut stale = manifest.clone();
        stale.modules.get_mut("blog").unwrap().version = Some("99.0.0".into());
        let stale = PlatformCompositionService::manifest_snapshot_json(&stale).unwrap();
        let hash = rustok_api::manifest_hash::hash_manifest_snapshot(&stale);
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "UPDATE platform_state SET revision = revision + 1, manifest_json = ?, manifest_hash = ? WHERE id = 'active'",
            [stale.to_string().into(), hash.into()],
        )).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert!(matches!(
            admission.0.admit(&txn, storage).await,
            Err(BlogError::Invariant(_))
        ));
        txn.rollback().await.unwrap();

        // Remove Blog from the serving selection but leave a tenant override
        // and the old compiled registry in place.
        let now = chrono::Utc::now();
        tenant_modules::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            module_slug: Set("blog".into()),
            allowed: sea_orm::NotSet,
            enabled: Set(Some(true)),
            settings: Set(serde_json::json!({})),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let mut next = manifest.clone();
        next.modules.remove("blog");
        next.settings.default_enabled.retain(|slug| slug != "blog");
        let next = PlatformCompositionService::manifest_snapshot_json(&next).unwrap();
        let hash = rustok_api::manifest_hash::hash_manifest_snapshot(&next);
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "UPDATE platform_state SET revision = revision + 1, manifest_json = ?, manifest_hash = ? WHERE id = 'active'",
            [next.to_string().into(), hash.into()],
        )).await.unwrap();
        let txn = db.begin().await.unwrap();
        assert!(matches!(
            admission.0.admit(&txn, storage).await,
            Err(BlogError::Forbidden(_))
        ));
        txn.rollback().await.unwrap();

        db.execute_unprepared(
            "UPDATE platform_state SET manifest_hash = 'invalid' WHERE id = 'active'",
        )
        .await
        .unwrap();
        let txn = db.begin().await.unwrap();
        assert!(matches!(
            admission.0.admit(&txn, storage).await,
            Err(BlogError::Invariant(_))
        ));
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn document_policy_observes_durable_continuity_even_when_enabled_set_returns() {
        use crate::models::{_entities::tenant_modules, tenants};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Set};

        struct OptionalContent;
        impl rustok_core::MigrationSource for OptionalContent {
            fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
                vec![]
            }
        }
        #[async_trait::async_trait]
        impl rustok_core::RusToKModule for OptionalContent {
            fn slug(&self) -> &'static str {
                "content"
            }
            fn name(&self) -> &'static str {
                "Document policy fixture"
            }
            fn description(&self) -> &'static str {
                "Optional content policy fixture"
            }
            fn version(&self) -> &'static str {
                "0.1.0"
            }
        }

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Document policy", "document-policy")
            .insert(&db)
            .await
            .unwrap();
        let other = tenants::ActiveModel::new("Other", "other-document-policy")
            .insert(&db)
            .await
            .unwrap();
        let registry = ModuleRegistry::new()
            .register(rustok_events_module::EventsModule)
            .register(OptionalContent);
        let cache = ModuleEffectivePolicyCache::new();
        let reader = ServerEffectiveModulePolicyReader::shared_cached(
            db.clone(),
            registry.clone(),
            cache.clone(),
        );
        let owners = Arc::new(BTreeMap::new());
        let search_reader = ServerEffectiveModulePolicyReader::shared(db.clone(), registry.clone());
        assert!(
            reader
                .0
                .resolve_document_policy(tenant.id, "nonce")
                .await
                .is_err()
        );
        let mut manifest: crate::modules::ModulesManifest =
            toml::from_str(include_str!("../../../../modules.toml")).unwrap();
        let selected = ["events", "content"];
        manifest
            .modules
            .retain(|slug, _| selected.contains(&slug.as_str()));
        manifest.settings.default_enabled = selected.into_iter().map(str::to_string).collect();
        ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(
                &PlatformCompositionService::manifest_snapshot_json(&manifest).unwrap(),
                "document-policy-test",
            )
            .await
            .unwrap();

        // Search must accept the serving manifest default without an override.
        assert!(
            search_module_is_enabled(&search_reader, tenant.id, "content")
                .await
                .unwrap()
        );
        assert!(
            !search_module_is_enabled(&search_reader, tenant.id, "absent-module")
                .await
                .unwrap()
        );

        let now = chrono::Utc::now();
        let mut row = tenant_modules::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            module_slug: Set("content".into()),
            allowed: sea_orm::NotSet,
            enabled: Set(Some(true)),
            settings: Set(serde_json::json!({})),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let first = reader
            .0
            .resolve_document_policy(tenant.id, "nonce")
            .await
            .unwrap();
        assert!(first.enabled_module_slugs().contains(&"content".to_owned()));
        // Populate the ordinary TTL cache. Document reads must never use it.
        assert_eq!(
            reader
                .0
                .resolve(tenant.id)
                .await
                .unwrap()
                .enabled_module_slugs(),
            first.enabled_module_slugs()
        );
        let other_first = reader
            .0
            .resolve_document_policy(other.id, "nonce")
            .await
            .unwrap();
        assert_ne!(other_first.binding(), first.binding());
        assert_eq!(
            reader
                .0
                .resolve_document_policy(tenant.id, "nonce")
                .await
                .unwrap(),
            first
        );
        assert_ne!(
            reader
                .0
                .resolve_document_policy(tenant.id, "other")
                .await
                .unwrap()
                .binding(),
            first.binding()
        );

        let mut change: tenant_modules::ActiveModel = row.into();
        change.enabled = Set(Some(false));
        row = change.update(&db).await.unwrap();
        let disabled = reader
            .0
            .resolve_document_policy(tenant.id, "nonce")
            .await
            .unwrap();
        assert!(
            !disabled
                .enabled_module_slugs()
                .contains(&"content".to_owned())
        );
        assert!(!disabled.matches_binding(first.binding()));
        // Another replica can change the owner without this process receiving
        // the invalidation yet. Advisory cached reads may still show Content,
        // but credential/recipient authorities must deny its grants immediately.
        assert!(
            cache
                .get_latest(tenant.id)
                .unwrap()
                .0
                .into_enabled_modules()
                .contains("content")
        );
        let live = crate::services::rbac_module_availability::resolve_authoritative_permission_availability(
            &db, &registry, &owners, tenant.id
        ).await.unwrap();
        assert!(!live.is_module_enabled("content"));
        assert!(
            !search_module_is_enabled(&search_reader, tenant.id, "content")
                .await
                .unwrap()
        );
        let mut change: tenant_modules::ActiveModel = row.into();
        change.enabled = Set(Some(true));
        change.update(&db).await.unwrap();
        let restored = reader
            .0
            .resolve_document_policy(tenant.id, "nonce")
            .await
            .unwrap();
        assert_eq!(
            restored.enabled_module_slugs(),
            first.enabled_module_slugs()
        );
        assert!(!restored.matches_binding(first.binding()));
        assert_eq!(
            reader
                .0
                .resolve_document_policy(tenant.id, "nonce")
                .await
                .unwrap(),
            restored
        );
        assert_eq!(
            reader
                .0
                .resolve_document_policy(other.id, "nonce")
                .await
                .unwrap(),
            other_first
        );
        let live_reader = ServerEffectiveModulePolicyReader::shared(db.clone(), registry.clone());
        assert!(
            search_module_is_enabled(&live_reader, tenant.id, "content")
                .await
                .unwrap()
        );
        let grant_writer = ModuleControlPlane::new(db.clone())
            .lifecycle(&registry, vec!["events".into(), "content".into()]);
        let key = uuid::Uuid::new_v4();
        grant_writer
            .set_native_module_grant(
                rustok_modules::NativeModuleGrantCommand {
                    acting_tenant_id: other.id,
                    module_slug: "content".into(),
                    allowed: false,
                    expected_revision: 0,
                    context: rustok_modules::ModuleCommandContext {
                        actor_id: uuid::Uuid::new_v4(),
                        tenant_id: Some(tenant.id),
                        trace_id: "document-policy-grant-fixture".into(),
                        correlation_id: key,
                        idempotency_key: key,
                    },
                },
                |_| Box::pin(async { Ok(()) }),
                |_, ()| Box::pin(async { Ok(()) }),
            )
            .await
            .unwrap();
        assert!(
            !search_module_is_enabled(&live_reader, tenant.id, "content")
                .await
                .unwrap()
        );
        assert!(
            search_module_is_enabled(&live_reader, other.id, "content")
                .await
                .unwrap()
        );
        assert_eq!(
            reader
                .0
                .resolve_document_policy(other.id, "nonce")
                .await
                .unwrap(),
            other_first
        );
        assert!(
            !reader
                .0
                .resolve_document_policy(tenant.id, "nonce")
                .await
                .unwrap()
                .matches_binding(restored.binding())
        );

        db.execute_unprepared(
            "UPDATE platform_state SET manifest_hash = 'invalid' WHERE id = 'active'",
        )
        .await
        .unwrap();
        assert!(
            reader
                .0
                .resolve_document_policy(tenant.id, "nonce")
                .await
                .is_err()
        );
    }

    fn sample_policy(digest_char: char) -> ModuleEffectivePolicy {
        serde_json::from_value(serde_json::json!({
            "policy_revision": format!("sha256:{}", digest_char.to_string().repeat(64)),
            "enabled_modules": [],
            "decisions": {}
        }))
        .expect("valid policy fixture")
    }

    #[tokio::test]
    async fn policy_cache_hit_does_not_load_owner_again() {
        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let expected = sample_policy('a');
        let stamp = cache.begin_read().unwrap();
        assert!(
            cache
                .insert_if_current(&stamp, tenant, expected.clone())
                .unwrap()
        );
        let calls = Cell::new(0);
        let actual = resolve_policy_with_cache(tenant, &cache, || {
            calls.set(calls.get() + 1);
            async { Ok(sample_policy('b')) }
        })
        .await
        .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(calls.get(), 0);
    }

    #[tokio::test]
    async fn invalidated_in_flight_policy_is_discarded_and_reloaded() {
        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let calls = Cell::new(0);
        let cache_ref = &cache;
        let actual = resolve_policy_with_cache(tenant, &cache, || {
            let attempt = calls.get();
            calls.set(attempt + 1);
            let cache = cache_ref;
            async move {
                if attempt == 0 {
                    cache.invalidate_tenant(tenant);
                    Ok(sample_policy('a'))
                } else {
                    Ok(sample_policy('b'))
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(actual, sample_policy('b'));
        assert_eq!(cache.get_latest(tenant).unwrap().0, actual);
    }

    #[tokio::test]
    async fn invalidation_while_owner_read_is_suspended_fences_completion() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::sync::Barrier;

        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let started = Arc::new(Barrier::new(2));
        let resume = Arc::new(Barrier::new(2));
        let calls = Arc::new(AtomicUsize::new(0));
        let task_cache = cache.clone();
        let task_started = Arc::clone(&started);
        let task_resume = Arc::clone(&resume);
        let task_calls = Arc::clone(&calls);
        let task = tokio::spawn(async move {
            resolve_policy_with_cache(tenant, &task_cache, || {
                let attempt = task_calls.fetch_add(1, Ordering::SeqCst);
                let started = Arc::clone(&task_started);
                let resume = Arc::clone(&task_resume);
                async move {
                    if attempt == 0 {
                        started.wait().await;
                        resume.wait().await;
                        Ok(sample_policy('a'))
                    } else {
                        Ok(sample_policy('b'))
                    }
                }
            })
            .await
        });
        started.wait().await;
        assert!(!cache.invalidate_tenant(tenant));
        resume.wait().await;
        let actual = task.await.unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(actual, sample_policy('b'));
        assert_eq!(cache.get_latest(tenant).unwrap().0, actual);
    }

    #[tokio::test]
    async fn competing_fill_is_read_instead_of_overwritten() {
        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let calls = Cell::new(0);
        let cache_ref = &cache;
        let actual = resolve_policy_with_cache(tenant, &cache, || {
            calls.set(calls.get() + 1);
            let cache = cache_ref;
            async move {
                let competing_stamp = cache.begin_read().unwrap();
                assert!(
                    cache
                        .insert_if_current(&competing_stamp, tenant, sample_policy('b'))
                        .unwrap()
                );
                Ok(sample_policy('a'))
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(actual, sample_policy('b'));
        assert_eq!(cache.get_latest(tenant).unwrap().0, actual);
    }

    #[tokio::test]
    async fn repeated_invalidation_returns_error_without_caching_stale_results() {
        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let calls = Cell::new(0);
        let cache_ref = &cache;
        let result = resolve_policy_with_cache(tenant, &cache, || {
            calls.set(calls.get() + 1);
            let cache = cache_ref;
            async move {
                cache.invalidate_tenant(tenant);
                Ok(sample_policy('a'))
            }
        })
        .await;
        assert!(matches!(
            result,
            Err(PlatformCompositionError::EffectivePolicy(_))
        ));
        assert_eq!(calls.get(), 3);
        assert!(cache.get_latest(tenant).is_none());
    }

    #[tokio::test]
    async fn owner_failure_is_propagated_without_caching() {
        let cache = ModuleEffectivePolicyCache::new();
        let tenant = uuid::Uuid::new_v4();
        let result = resolve_policy_with_cache(tenant, &cache, || async {
            Err(PlatformCompositionError::EffectivePolicy(
                "owner failed".into(),
            ))
        })
        .await;
        assert!(matches!(
            result,
            Err(PlatformCompositionError::EffectivePolicy(message)) if message == "owner failed"
        ));
        assert!(cache.get_latest(tenant).is_none());
    }

    #[test]
    fn static_lifecycle_revision_projection_uses_owner_module_slug_and_browser_safe_revision() {
        let tenant_id = uuid::Uuid::nil();
        let revisions = project_static_lifecycle_revisions(BTreeMap::from([(
            "owner-map-key-is-not-the-contract".to_string(),
            StaticTenantLifecycleSnapshot {
                tenant_id,
                module_slug: "catalog".to_string(),
                revision: 42,
                active_idempotency_key: None,
            },
        )]))
        .expect("a browser-safe owner revision must project");

        assert_eq!(revisions, BTreeMap::from([("catalog".to_string(), 42)]));
    }

    #[test]
    fn static_lifecycle_revision_projection_fails_closed_for_out_of_range_revision() {
        let result = project_static_lifecycle_revisions(BTreeMap::from([(
            "catalog".to_string(),
            StaticTenantLifecycleSnapshot {
                tenant_id: uuid::Uuid::nil(),
                module_slug: "catalog".to_string(),
                revision: u64::MAX,
                active_idempotency_key: None,
            },
        )]));

        assert_eq!(result, Err(StaticModuleLifecycleReaderError::Unavailable));
    }
}
