#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, SharedStaticModuleSettingsReader,
    StorageScope,
};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::services::RevisionService;
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumModule,
    ForumReactionSubjectProviderFactory, ReplyService, TopicService,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_reactions_embedded::ReactionSubjectProviderFactory;
use rustok_reactions_ports::{
    ReactionProviderError, ReactionSourceSlug, ReactionSubjectAccess, ReactionSubjectAuthorization,
    ReactionSubjectKind, ReactionSubjectRef, ReactionSubjectRequest,
};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn fixture() -> (DatabaseConnection, TransactionalEventBus) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL)")
        .await
        .unwrap();
    let schema = SchemaManager::new(&db);
    for migration in OutboxModule
        .migrations()
        .into_iter()
        .chain(TaxonomyModule.migrations())
    {
        migration.up(&schema).await.unwrap();
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .unwrap();
    for migration in ForumModule.migrations() {
        migration.up(&schema).await.unwrap();
    }
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, bus)
}

struct ReactionSettings;
#[async_trait::async_trait]
impl rustok_api::StaticModuleSettingsReader for ReactionSettings {
    async fn settings(
        &self,
        _: Uuid,
        module: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError> {
        assert_eq!(module, "forum");
        Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({
                "use_reactions": true, "allow_anonymous_reading": true
            }),
        }))
    }
}

fn subject(
    storage: StorageScope,
    kind: &str,
    id: Uuid,
    revision: u64,
    actor: Option<Uuid>,
) -> ReactionSubjectRequest {
    ReactionSubjectRequest {
        subject: ReactionSubjectRef::new(
            storage.for_adapter(),
            ReactionSourceSlug::new("forum").unwrap(),
            ReactionSubjectKind::new(kind).unwrap(),
            id,
            revision,
        )
        .unwrap(),
        access: ReactionSubjectAccess::Read { actor_id: actor },
    }
}
fn anonymous(storage: StorageScope) -> PortContext {
    storage
        .port_context(
            PortActor::service("forum-reaction-fixture"),
            "en",
            "reaction-test",
        )
        .with_deadline(Duration::from_secs(5))
}

#[tokio::test]
async fn selected_reactions_use_exact_live_scope_revision_and_recipient_permission_sqlite() {
    let (db, bus) = fixture().await;
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let foreign = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let actor = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO users(id, tenant_id) VALUES (?, ?)",
        [actor.into(), storage.for_adapter().into()],
    ))
    .await
    .unwrap();
    let admin = SecurityContext::new(UserRole::Admin, Some(actor));
    let taxonomy = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
    let settings = posting_cooldown::zero_cooldown_providers_with(
        serde_json::json!({"allow_anonymous_reading":true,"use_reactions":true}),
    );
    let category = CategoryService::new(db.clone())
        .with_taxonomy_port(taxonomy.clone())
        .create(
            storage,
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Reactions".into(),
                slug: "reactions".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .unwrap();
    let topic = TopicService::new(db.clone(), bus.clone())
        .with_taxonomy_port(taxonomy.clone())
        .with_settings_providers(settings.clone())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Reaction owner".into(),
                slug: Some("reaction-owner".into()),
                body: rustok_api::RichTextDocument::single_paragraph("topic"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .unwrap();
    let reply = ReplyService::new(db.clone(), bus)
        .with_taxonomy_port(taxonomy.clone())
        .with_settings_providers(settings)
        .create(
            storage,
            admin,
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("reply"),
                parent_reply_id: None,
            },
        )
        .await
        .unwrap();

    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(taxonomy)
        .with_shared_value(SharedStaticModuleSettingsReader(Arc::new(ReactionSettings)));
    let provider = ForumReactionSubjectProviderFactory.build(&host).unwrap();
    let revisions = RevisionService::new(db.clone());
    let topic_revision = revisions
        .current_topic_revision(storage, topic.id)
        .await
        .unwrap();
    let reply_revision = revisions
        .current_reply_revision(storage, reply.id)
        .await
        .unwrap();
    for (kind, id, revision) in [
        ("topic", topic.id, topic_revision),
        ("reply", reply.id, reply_revision),
    ] {
        assert!(matches!(
            provider
                .authorize(
                    anonymous(storage),
                    subject(storage, kind, id, revision, None)
                )
                .await
                .unwrap(),
            ReactionSubjectAuthorization::Allowed { .. }
        ));
        assert_eq!(
            provider
                .authorize(
                    anonymous(storage),
                    subject(storage, kind, id, revision + 1, None)
                )
                .await
                .unwrap_err(),
            ReactionProviderError::Conflict
        );
        assert_eq!(
            provider
                .authorize(
                    anonymous(foreign),
                    subject(foreign, kind, id, revision, None)
                )
                .await
                .unwrap(),
            ReactionSubjectAuthorization::Unavailable
        );
        let denied = storage
            .port_context(PortActor::user(actor.to_string()), "en", "reaction-test")
            .with_role("customer")
            .with_claim(Permission::USERS_READ.to_string())
            .with_deadline(Duration::from_secs(5));
        assert_eq!(
            provider
                .authorize(denied, subject(storage, kind, id, revision, Some(actor)))
                .await
                .unwrap(),
            ReactionSubjectAuthorization::Unavailable
        );
    }
}
