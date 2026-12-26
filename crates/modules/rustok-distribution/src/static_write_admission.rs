//! Standalone operational host adapter for Blog's transaction admission.
//! Modules remains the authority for composition and effective policy; the
//! distribution supplies compiled definitions and package-owned co-requisites.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_blog::services::{ScheduledPublishAdmission, SharedScheduledPublishAdmission};
use rustok_blog::{BlogError, BlogResult};
use rustok_core::ModuleRegistry;
use rustok_manifest::ModulesManifest;
use rustok_modules::{
    ModuleCompositionSnapshot, ModuleControlPlane, ModuleEffectivePolicyCoRequisite,
    ModuleLifecycleDbWriterError,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
#[cfg(test)]
use uuid::Uuid;

/// Attach the selected distribution's authority without replacing a provider
/// already supplied by an integrated host. No database or disk reads happen
/// during provider listing; write admission verifies the current composition.
pub fn attach_standalone_blog_admission(host: HostRuntimeContext) -> HostRuntimeContext {
    if host
        .shared_get::<SharedScheduledPublishAdmission>()
        .is_some()
    {
        return host;
    }
    let registry = host
        .shared_get::<ModuleRegistry>()
        .unwrap_or_else(crate::build_registry);
    let manifest_path = std::env::var_os("RUSTOK_MODULES_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../modules.toml"));
    let root = manifest_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let package_registry = registry.clone();
    let db = host.db_clone();
    host.with_shared_value(blog_scheduled_publish_admission(
        db,
        registry,
        move |snapshot| resolve_inputs(snapshot, &package_registry, &root),
    ))
}

/// Compose an admission adapter from the same Auth and Modules contracts
/// for every trusted Blog host. The supplied resolver maps package inputs.
pub fn blog_scheduled_publish_admission(
    db: DatabaseConnection,
    registry: ModuleRegistry,
    resolve_inputs: impl Fn(
        ModuleCompositionSnapshot,
    ) -> Result<PolicyInputs, ModuleLifecycleDbWriterError>
    + Send
    + Sync
    + 'static,
) -> SharedScheduledPublishAdmission {
    SharedScheduledPublishAdmission(Arc::new(StaticBlogAdmission {
        db,
        registry,
        resolve_inputs,
    }))
}

struct StaticBlogAdmission<F> {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    resolve_inputs: F,
}

#[async_trait::async_trait]
impl<F> ScheduledPublishAdmission for StaticBlogAdmission<F>
where
    F: Fn(ModuleCompositionSnapshot) -> Result<PolicyInputs, ModuleLifecycleDbWriterError>
        + Send
        + Sync,
{
    async fn admit(
        &self,
        transaction: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
    ) -> BlogResult<()> {
        let tenant_id = storage.for_adapter();
        if !rustok_auth::lock_active_auth_tenant(transaction, tenant_id).await? {
            return Err(BlogError::Forbidden("Blog tenant is unavailable".into()));
        }
        let enabled = ModuleControlPlane::new(self.db.clone())
            .policy_revision_consumer()
            .lock_enabled_static_module_in_transaction(transaction, tenant_id, &self.registry, "blog", &self.resolve_inputs)
            .await
            .map_err(|error| {
                tracing::warn!(tenant_id = %tenant_id, error = %error, "Blog scheduled policy unavailable");
                BlogError::invariant("Blog scheduled publication policy unavailable")
            })?;
        if !enabled {
            return Err(BlogError::Forbidden(
                "Blog is not enabled for this tenant".into(),
            ));
        }
        Ok(())
    }
}

type PolicyInputs = (Vec<String>, Vec<ModuleEffectivePolicyCoRequisite>);

fn configuration(message: impl Into<String>) -> ModuleLifecycleDbWriterError {
    ModuleLifecycleDbWriterError::Configuration(message.into())
}

fn resolve_inputs(
    snapshot: ModuleCompositionSnapshot,
    registry: &ModuleRegistry,
    package_root: &Path,
) -> Result<PolicyInputs, ModuleLifecycleDbWriterError> {
    // Never bootstrap from the local modules.toml or use its default_enabled
    // values. Only the digest-verified, locked serving snapshot is authoritative.
    let manifest: ModulesManifest = serde_json::from_value(snapshot.manifest)
        .map_err(|error| configuration(format!("invalid serving composition: {error}")))?;
    let defaults = manifest
        .settings
        .and_then(|settings| settings.default_enabled)
        .ok_or_else(|| configuration("serving composition has no enablement defaults"))?;
    if !manifest.modules.contains_key("blog") {
        return Ok((defaults, Vec::new()));
    }

    // A compiled superset could revive an unselected dependency through a
    // retained override; a subset could silently omit relevant co-requisites.
    // Host-only extensions need not be represented as RusToKModule entries.
    for module in registry.list() {
        if !manifest.modules.contains_key(module.slug()) {
            return Err(configuration(format!(
                "compiled module '{}' is absent from the serving composition",
                module.slug()
            )));
        }
    }
    let root = package_root
        .canonicalize()
        .map_err(|error| configuration(format!("package root unavailable: {error}")))?;
    let mut corequisites = Vec::new();
    for (slug, spec) in &manifest.modules {
        let compiled = registry.get(slug);
        if compiled.is_none() && spec.runtime != "extension" {
            return Err(configuration(format!(
                "serving module '{slug}' is absent from the compiled registry"
            )));
        }
        // A missing package is not proof that it declares no co-requisites.
        // External/promoted sources must be materialized as verified package
        // paths before this standalone adapter can admit writes.
        let relative = spec
            .path
            .as_ref()
            .filter(|_| spec.source == "path")
            .ok_or_else(|| configuration(format!("package evidence unavailable for '{slug}'")))?;
        let path = root
            .join(relative)
            .join("rustok-module.toml")
            .canonicalize()
            .map_err(|error| configuration(format!("package '{slug}' unavailable: {error}")))?;
        if !path.starts_with(&root) {
            return Err(configuration(format!(
                "package '{slug}' escapes the package root"
            )));
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|error| configuration(format!("package '{slug}' unreadable: {error}")))?;
        let package = rustok_manifest::parse_module_package_manifest(&raw)
            .map_err(|error| configuration(format!("package '{slug}' invalid: {error}")))?;
        if package.module.slug != *slug {
            return Err(configuration(format!(
                "package identity mismatch for '{slug}'"
            )));
        }
        if let Some(module) = compiled {
            if package.module.version != module.version()
                || spec
                    .version
                    .as_deref()
                    .is_some_and(|version| version != module.version())
            {
                return Err(configuration(format!(
                    "package version mismatch for '{slug}'"
                )));
            }
            let declared = spec
                .depends_on
                .iter()
                .flatten()
                .map(String::as_str)
                .chain(package.dependencies.keys().map(String::as_str))
                .collect::<BTreeSet<_>>();
            let compiled_dependencies = module
                .dependencies()
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            if declared != compiled_dependencies {
                return Err(configuration(format!(
                    "package dependency mismatch for '{slug}'"
                )));
            }
        }
        let requirements = rustok_manifest::parse_package_corequisites(&raw).map_err(|error| {
            configuration(format!(
                "package co-requisites for '{slug}' invalid: {error}"
            ))
        })?;
        corequisites.extend(requirements.into_iter().map(
            |(required_module_slug, version_requirement)| ModuleEffectivePolicyCoRequisite {
                module_slug: slug.clone(),
                required_module_slug,
                version_requirement,
            },
        ));
    }
    Ok((defaults, corequisites))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(manifest: serde_json::Value) -> ModuleCompositionSnapshot {
        ModuleCompositionSnapshot {
            revision: 1,
            manifest_hash: "fixture".into(),
            manifest,
        }
    }

    #[tokio::test]
    async fn standalone_binding_retains_integrated_host_authority() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let supplied = blog_scheduled_publish_admission(db.clone(), ModuleRegistry::new(), |_| {
            panic!("provider discovery must not resolve locked policy");
        });
        let host = attach_standalone_blog_admission(
            HostRuntimeContext::new(db).with_shared_value(supplied.clone()),
        );
        let selected = host
            .shared_get::<SharedScheduledPublishAdmission>()
            .unwrap();
        assert!(Arc::ptr_eq(&supplied.0, &selected.0));
    }

    #[tokio::test]
    async fn standalone_admission_and_scheduled_write_roll_back_together() {
        use rustok_blog::{BlogPostStatus, PostService, dto::CreatePostInput};
        use rustok_core::{
            MigrationSource, SecurityContext, UserRole, events::TransactionalEventBus,
        };
        use rustok_outbox::{OutboxTransport, SysEventsMigration};
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN, updated_at TEXT);
             CREATE TABLE tenant_identity_keys (id UUID PRIMARY KEY);
             CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id UUID, module_slug TEXT, enabled BOOLEAN);
             CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision INTEGER, manifest_json TEXT,
                 manifest_hash TEXT, updated_by TEXT, created_at TEXT, updated_at TEXT);
             CREATE TABLE module_policy_revision_cursors (tenant_id TEXT, consumer_key TEXT,
                 current_revision TEXT, current_sequence INTEGER, updated_at TEXT,
                 PRIMARY KEY (tenant_id, consumer_key));",
        )
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        SysEventsMigration.up(&manager).await.unwrap();
        for migration in rustok_taxonomy::TaxonomyModule
            .migrations()
            .into_iter()
            .chain(rustok_blog::BlogModule.migrations())
        {
            migration.up(&manager).await.unwrap();
        }

        let tenant = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant).unwrap();
        for sql in [
            "INSERT INTO tenants VALUES (?, 1, CURRENT_TIMESTAMP)",
            "INSERT INTO tenant_identity_keys VALUES (?)",
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                [tenant.into()],
            ))
            .await
            .unwrap();
        }
        let registry = ModuleRegistry::new()
            .register(rustok_events_module::EventsModule)
            .register(rustok_channel::ChannelModule)
            .register(rustok_content::ContentModule)
            .register(rustok_taxonomy::TaxonomyModule)
            .register(rustok_blog::BlogModule);
        let mut modules = serde_json::Map::new();
        for module in registry.list() {
            let slug = module.slug();
            let package = if slug == "events" {
                "rustok-events-module".to_string()
            } else {
                format!("rustok-{slug}")
            };
            modules.insert(
                slug.into(),
                json!({
                    "crate": package, "source": "path", "path": format!("crates/modules/{package}"),
                    "version": module.version(), "depends_on": module.dependencies()
                }),
            );
        }
        let mut manifest = json!({"schema": 2, "modules": modules, "settings": {
            "default_enabled": ["events", "channel", "content", "taxonomy", "blog"]
        }});
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let compiled = registry.clone();
        let admission = blog_scheduled_publish_admission(db.clone(), registry, move |snapshot| {
            resolve_inputs(snapshot, &compiled, &root)
        });
        let owner = ModuleControlPlane::new(db.clone());
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let service =
            PostService::new(db.clone(), events).with_scheduled_publish_admission(admission);
        let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let post = service
            .create_post(
                storage,
                actor.clone(),
                CreatePostInput {
                    command_id: Uuid::new_v4(),
                    locale: "en".into(),
                    title: "Scheduled contract".into(),
                    content: rustok_blog::richtext::article_document_from_plain_text("Test draft"),
                    excerpt: None,
                    slug: Some("scheduled-contract".into()),
                    publish: false,
                    tags: vec![],
                    category_id: None,
                    featured_image_url: None,
                    seo_title: None,
                    seo_description: None,
                    channel_slugs: None,
                    metadata: None,
                    scheduled_at: None,
                },
            )
            .await
            .unwrap();
        let due = (chrono::Utc::now() - chrono::Duration::hours(1)).fixed_offset();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE blog_posts SET scheduled_at = ? WHERE id = ?",
            [due.into(), post.into()],
        ))
        .await
        .unwrap();
        let events_before = event_count(&db).await;

        let missing = service.publish_scheduled_posts(storage, 1).await.unwrap();
        assert!(matches!(
            missing.interruption,
            Some(BlogError::Invariant(_))
        ));
        assert!(missing.published_ids.is_empty());
        manifest["modules"]["blog"]["version"] = json!("99.0.0");
        owner
            .composition()
            .ensure_active_snapshot(&manifest, "blog-contract-test")
            .await
            .unwrap();
        let stale = service.publish_scheduled_posts(storage, 1).await.unwrap();
        assert!(matches!(stale.interruption, Some(BlogError::Invariant(_))));
        assert!(stale.published_ids.is_empty());
        assert_eq!(service.count_due_scheduled_posts(storage).await.unwrap(), 1);
        assert_eq!(event_count(&db).await, events_before);

        db.execute_unprepared("DELETE FROM platform_state")
            .await
            .unwrap();
        manifest["modules"]["blog"]["version"] =
            json!(rustok_core::RusToKModule::version(&rustok_blog::BlogModule));
        owner
            .composition()
            .ensure_active_snapshot(&manifest, "blog-contract-test")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER reject_scheduled_outbox BEFORE INSERT ON sys_events
             BEGIN SELECT RAISE(ABORT, 'fixture outbox failure'); END;",
        )
        .await
        .unwrap();
        let failed = service.publish_scheduled_posts(storage, 1).await.unwrap();
        assert!(failed.interruption.is_none(), "{:?}", failed.interruption);
        assert_eq!(failed.unconfirmed_attempts, 1);
        assert!(failed.published_ids.is_empty());
        assert_eq!(service.count_due_scheduled_posts(storage).await.unwrap(), 1);
        assert_eq!(event_count(&db).await, events_before);
        assert!(
            owner
                .policy_revision_consumer()
                .observe_lifecycle_cursor(tenant)
                .await
                .unwrap()
                .is_none()
        );

        db.execute_unprepared("DROP TRIGGER reject_scheduled_outbox")
            .await
            .unwrap();
        let retry = service.publish_scheduled_posts(storage, 1).await.unwrap();
        assert!(!retry.needs_retry(), "{retry:?}");
        assert_eq!(retry.published_ids, vec![post]);
        assert_eq!(
            service
                .get_post(storage, actor, post, "en")
                .await
                .unwrap()
                .status,
            BlogPostStatus::Published
        );
        assert_eq!(event_count(&db).await, events_before + 1);
        assert!(
            owner
                .policy_revision_consumer()
                .observe_lifecycle_cursor(tenant)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            service
                .publish_scheduled_posts(storage, 1)
                .await
                .unwrap()
                .published_ids
                .is_empty()
        );
        assert_eq!(event_count(&db).await, events_before + 1);
    }

    async fn event_count(db: &DatabaseConnection) -> i64 {
        use sea_orm::ConnectionTrait;
        db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
    }

    #[test]
    fn absent_blog_does_not_open_package_evidence() {
        let (defaults, corequisites) = resolve_inputs(
            snapshot(
                json!({"schema": 2, "modules": {}, "settings": {"default_enabled": ["blog"]}}),
            ),
            &ModuleRegistry::new().register(rustok_blog::BlogModule),
            Path::new("not-needed"),
        )
        .unwrap();
        assert_eq!(defaults, vec!["blog"]);
        assert!(corequisites.is_empty());
    }

    #[test]
    fn missing_compiled_module_and_missing_package_evidence_fail_closed() {
        let manifest = json!({
            "schema": 2,
            "modules": {"blog": {"crate": "rustok-blog", "source": "path", "path": "missing-blog"}},
            "settings": {"default_enabled": []}
        });
        assert!(
            resolve_inputs(
                snapshot(manifest.clone()),
                &ModuleRegistry::new(),
                Path::new(".")
            )
            .is_err()
        );
        assert!(
            resolve_inputs(
                snapshot(manifest),
                &ModuleRegistry::new().register(rustok_blog::BlogModule),
                Path::new("."),
            )
            .is_err()
        );
    }
}
