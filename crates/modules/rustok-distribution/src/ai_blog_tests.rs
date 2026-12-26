use crate::ai_integration::fixtures;
use rustok_core::ModuleRegistry;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use rustok_ai::blog_draft::{AiBlogDraftCopy, AiBlogDraftRevision, SharedAiBlogDraftFactory};
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortErrorKind,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_blog::{BlogPostStatus, PostService};
use rustok_core::{
    SecurityContext, UserRole, events::TransactionalEventBus, module::MigrationSource,
};
use rustok_outbox::{OutboxTransport, SysEventsMigration};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

struct TenantPolicy {
    blog: AtomicBool,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        _storage: rustok_api::StorageScope,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "blog-test".to_owned(),
            decisions: ["ai", "blog"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.to_owned(),
                    enabled: match slug {
                        "blog" => self.blog.load(Ordering::SeqCst),
                        _ => true,
                    },
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: "blog-test".to_owned(),
                    denial_reasons: vec![],
                })
                .collect(),
        })
    }
}

fn context(tenant: Uuid, actor: PortActor) -> PortContext {
    PortContext::new(tenant.to_string(), actor, "en", "ai-blog-test")
        .with_deadline(std::time::Duration::from_secs(3))
}

async fn insert_actor(db: &DatabaseConnection, tenant: Uuid, slug: &str) -> PortActor {
    let user = Uuid::new_v4();
    let role = Uuid::new_v4();
    for (sql, values) in [
        (
            "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
            vec![user.into(), tenant.into()],
        ),
        (
            "INSERT INTO roles VALUES (?, ?, ?)",
            vec![role.into(), tenant.into(), slug.to_owned().into()],
        ),
        (
            "INSERT INTO user_roles VALUES (?, ?)",
            vec![user.into(), role.into()],
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            sql,
            values,
        ))
        .await
        .unwrap();
    }
    PortActor::user(user.to_string())
}

const PERMISSIONS: &[Permission] = &[
    Permission::BLOG_POSTS_READ,
    Permission::BLOG_POSTS_CREATE,
    Permission::BLOG_POSTS_UPDATE,
];
fn copy(target: Option<AiBlogDraftRevision>, title: &str) -> AiBlogDraftCopy {
    AiBlogDraftCopy {
        target,
        command_id: Uuid::new_v4(),
        title: title.into(),
        body: "Editorial paragraph".into(),
        slug: None,
        excerpt: None,
        seo_title: None,
        seo_description: None,
        tags: Vec::new(),
        category_id: None,
        featured_image_url: None,
    }
}

#[tokio::test]
async fn registered_binding_saves_localized_drafts_and_rejects_stale_or_public_targets() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await.unwrap();
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    for migration in rustok_blog::BlogModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    db.execute_unprepared(
        "CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL DEFAULT 'active');
         CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
         CREATE TABLE user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL)",
    )
    .await
    .unwrap();

    let tenant = Uuid::new_v4();
    let actor = insert_actor(&db, tenant, "manager").await;
    let user_id = Uuid::parse_str(&actor.id).unwrap();
    let other_actor = insert_actor(&db, tenant, "customer").await;
    let foreign_tenant = Uuid::new_v4();
    let foreign_actor = insert_actor(&db, foreign_tenant, "manager").await;
    fixtures::prepare(&db, "blog", "ai.blog_drafts").await;
    for (tenant, actor, role) in [
        (tenant, &actor, "manager"),
        (tenant, &other_actor, "customer"),
        (foreign_tenant, &foreign_actor, "manager"),
    ] {
        fixtures::grant(
            &db,
            tenant,
            Uuid::parse_str(&actor.id).unwrap(),
            role,
            PERMISSIONS,
        )
        .await;
    }
    let request = context(tenant, actor);
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let owner = PostService::new(db.clone(), events.clone());
    let owner_security = SecurityContext::from_permissions(
        UserRole::Manager,
        Some(user_id),
        [Permission::BLOG_POSTS_MANAGE],
    );
    let policy = Arc::new(TenantPolicy {
        blog: AtomicBool::new(true),
    });
    let ai_only = ModuleRegistry::new().register(rustok_ai::AiModule);
    let owner_only = ModuleRegistry::new().register(rustok_blog::BlogModule);
    for registry in [ai_only, owner_only] {
        let extensions = crate::build_runtime_extensions(&registry).unwrap();
        assert!(!extensions.contains::<SharedAiBlogDraftFactory>());
    }
    let registry = ModuleRegistry::new()
        .register(rustok_ai::AiModule)
        .register(rustok_blog::BlogModule);
    let mut extensions = crate::build_runtime_extensions(&registry).unwrap();
    assert!(super::register(&mut extensions).is_err());
    let factory = extensions.get::<SharedAiBlogDraftFactory>().unwrap();
    let host = fixtures::owner_readers(
        extensions.apply_to_host_runtime(HostRuntimeContext::new(db.clone())),
        &db,
    );
    assert!((factory.0)(&host).is_none());
    let port = (factory.0)(
        &host
            .with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()))
            .with_shared_value(events),
    )
    .unwrap();

    let no_write = port
        .prepare(request.clone(), &[Permission::BLOG_POSTS_READ], None)
        .await
        .unwrap_err();
    assert_eq!(no_write.kind, PortErrorKind::Forbidden);
    let service = port
        .prepare(context(tenant, PortActor::service("ai")), PERMISSIONS, None)
        .await
        .unwrap_err();
    assert_eq!(service.kind, PortErrorKind::Forbidden);
    assert!(
        port.prepare(request.clone(), PERMISSIONS, None)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        port.prepare(context(tenant, other_actor.clone()), PERMISSIONS, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let create = copy(None, "Original draft");
    for enabled in [&policy.blog] {
        enabled.store(false, Ordering::SeqCst);
        assert_eq!(
            port.prepare(request.clone(), PERMISSIONS, None)
                .await
                .unwrap_err()
                .code,
            "ai_integration.disabled"
        );
        assert_eq!(
            port.save(request.clone(), PERMISSIONS, create.clone())
                .await
                .unwrap_err()
                .code,
            "ai_integration.disabled"
        );
        enabled.store(true, Ordering::SeqCst);
    }
    fixtures::set_intent(&db, tenant, "blog_drafts", "disabled").await;
    assert_eq!(
        port.save(request.clone(), PERMISSIONS, create.clone())
            .await
            .unwrap_err()
            .code,
        "ai_integration.disabled"
    );
    fixtures::set_intent(&db, tenant, "blog_drafts", "inherit").await;
    fixtures::execute(
        &db,
        "INSERT INTO tenant_modules VALUES (?, 'ai_blog_connector', false, '{}')",
        [tenant.into()],
    )
    .await;
    assert_eq!(
        port.prepare(request.clone(), PERMISSIONS, None)
            .await
            .unwrap_err()
            .code,
        "ai_integration.transition_required"
    );
    fixtures::execute(
        &db,
        "DELETE FROM tenant_modules WHERE module_slug = 'ai_blog_connector'",
        [],
    )
    .await;
    let draft = port
        .save(request.clone(), PERMISSIONS, create.clone())
        .await
        .unwrap();
    assert_eq!(
        port.save(request.clone(), PERMISSIONS, create)
            .await
            .unwrap()
            .id,
        draft.id
    );
    assert_eq!(draft.body, "Editorial paragraph");
    assert_eq!(
        owner
            .get_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                owner_security.clone(),
                draft.id,
                "en"
            )
            .await
            .unwrap()
            .status,
        BlogPostStatus::Draft
    );
    assert_eq!(
        port.prepare(
            context(foreign_tenant, foreign_actor),
            PERMISSIONS,
            Some(draft.id)
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::NotFound
    );
    assert_eq!(
        port.prepare(context(tenant, other_actor), PERMISSIONS, Some(draft.id))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let target = AiBlogDraftRevision {
        id: draft.id,
        version: draft.version,
    };
    let mut french = request.clone();
    french.locale = "fr".into();
    let french_edit = copy(Some(target), "Brouillon traduit");
    let localized = port
        .save(french.clone(), PERMISSIONS, french_edit.clone())
        .await
        .unwrap();
    let replay = port
        .save(french.clone(), PERMISSIONS, french_edit.clone())
        .await
        .unwrap();
    assert_eq!(replay.version, localized.version);
    assert_eq!(replay.title, localized.title);
    let mut rebound = french_edit.clone();
    rebound.title = "Different command payload".into();
    assert_eq!(
        port.save(french.clone(), PERMISSIONS, rebound)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict,
    );
    let mut nil = french_edit.clone();
    nil.command_id = Uuid::nil();
    assert_eq!(
        port.save(french.clone(), PERMISSIONS, nil)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    assert_eq!(localized.locale, "fr");
    assert_eq!(localized.title, "Brouillon traduit");
    assert_eq!(
        port.prepare(request.clone(), PERMISSIONS, Some(draft.id))
            .await
            .unwrap()
            .unwrap()
            .title,
        "Original draft"
    );
    assert_eq!(
        port.save(request.clone(), PERMISSIONS, copy(Some(target), "stale"))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let later = port
        .save(
            french.clone(),
            PERMISSIONS,
            copy(
                Some(AiBlogDraftRevision {
                    id: localized.id,
                    version: localized.version,
                }),
                "Later draft",
            ),
        )
        .await
        .unwrap();
    assert_eq!(later.version, localized.version + 1);
    let stale_replay = port
        .save(french, PERMISSIONS, french_edit)
        .await
        .unwrap_err();
    assert_eq!(stale_replay.code, "blog.editorial_draft_changed");
    assert_eq!(stale_replay.kind, PortErrorKind::Conflict);

    let scheduled_id = owner
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            owner_security.clone(),
            rustok_blog::CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".into(),
                title: "Scheduled copy".into(),
                content: rustok_blog::richtext::article_document_from_plain_text(
                    "Editorial paragraph",
                ),
                excerpt: None,
                slug: None,
                publish: false,
                tags: Vec::new(),
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: Some(chrono::Utc::now() + chrono::Duration::days(1)),
            },
        )
        .await
        .unwrap();
    let scheduled = owner
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            owner_security.clone(),
            scheduled_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(scheduled.status, BlogPostStatus::Draft);
    assert!(scheduled.scheduled_at.is_some());
    assert_eq!(
        port.prepare(request.clone(), PERMISSIONS, Some(scheduled_id))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let scheduled_target = AiBlogDraftRevision {
        id: scheduled.id,
        version: scheduled.version,
    };
    assert_eq!(
        port.save(
            request.clone(),
            PERMISSIONS,
            copy(Some(scheduled_target), "must not overwrite")
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::Conflict
    );

    owner
        .publish_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            draft.id,
            owner_security.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        port.prepare(request.clone(), PERMISSIONS, Some(draft.id))
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let published = owner
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            owner_security,
            draft.id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(published.status, BlogPostStatus::Published);
    let published_target = AiBlogDraftRevision {
        id: published.id,
        version: published.version,
    };
    assert_eq!(
        port.save(
            request.clone(),
            PERMISSIONS,
            copy(Some(published_target), "must not overwrite")
        )
        .await
        .unwrap_err()
        .kind,
        PortErrorKind::Conflict
    );
    // A prepared request does not retain write permission after persisted grants are removed.
    assert!(
        port.prepare(request.clone(), PERMISSIONS, None)
            .await
            .unwrap()
            .is_none()
    );
    fixtures::execute(
        &db,
        "DELETE FROM role_permissions WHERE role_id IN
           (SELECT role_id FROM user_roles WHERE user_id = ?)",
        [user_id.into()],
    )
    .await;
    assert_eq!(
        port.save(request, PERMISSIONS, copy(None, "Revoked"))
            .await
            .unwrap_err()
            .code,
        "ai_integration.permission_denied"
    );
}
