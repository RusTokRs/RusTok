#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::Arc;

use rustok_api::{AuthContext, Permission, PortActor, PortContext};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumError,
    ForumModule, ListRepliesFilter, ListTopicsFilter, ModerationService, ReplyService,
    TopicService,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup_forum_test_db() -> DatabaseConnection {
    let db_url = format!(
        "sqlite:file:forum_solutions_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut opts = ConnectOptions::new(db_url);
    opts.max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);

    Database::connect(opts)
        .await
        .expect("failed to connect forum sqlite database")
}

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db = setup_forum_test_db().await;
    let schema = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("outbox migration should apply");
    }
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("taxonomy migration should apply");
    }
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (
            id TEXT NOT NULL PRIMARY KEY,
            tenant_id TEXT NOT NULL
        );",
    )
    .await
    .expect("users table fixture should apply");
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .expect("Flex cache generation migration prerequisite");
    let module = ForumModule;
    for migration in module.migrations() {
        migration
            .up(&schema)
            .await
            .expect("forum migration should apply");
    }

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus, Uuid::new_v4())
}

async fn create_category(
    service: &CategoryService,
    tenant_id: Uuid,
    security: SecurityContext,
    moderated: bool,
) -> rustok_forum::CategoryResponse {
    service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            security,
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated,
            },
        )
        .await
        .expect("category should be created")
}

#[tokio::test]
async fn topic_author_controls_solution_and_authorized_read_models() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply_service = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let moderation_service = ModerationService::new(db.clone(), event_bus);

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author_id = Uuid::new_v4();
    let author = SecurityContext::new(UserRole::Customer, Some(author_id));
    let non_author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let revoked = SecurityContext::from_permissions(UserRole::Customer, Some(author_id), []);

    let category = create_category(&category_service, tenant_id, admin, false).await;
    let topic = topic_service
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Solved topic".to_string(),
                slug: Some("solved-topic".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");
    let author_context = AuthContext {
        user_id: author_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::FORUM_TOPICS_UPDATE],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "user".into(),
    };
    assert!(ModerationService::can_manage_solution_as_author(
        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
        &topic,
        Some(&author_context),
    ));
    let guest_can_manage = ModerationService::can_manage_solution_as_author(
        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
        &topic,
        None,
    );
    assert!(!guest_can_manage);
    for auth in [
        AuthContext {
            tenant_id: Uuid::new_v4(),
            ..author_context.clone()
        },
        AuthContext {
            user_id: Uuid::new_v4(),
            ..author_context.clone()
        },
        AuthContext {
            permissions: Vec::new(),
            ..author_context.clone()
        },
        AuthContext {
            grant_type: "client_credentials".into(),
            ..author_context
        },
    ] {
        assert!(!ModerationService::can_manage_solution_as_author(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            &topic,
            Some(&auth),
        ));
    }
    // The cover editor is a separate author command; a solution permission
    // hint cannot grant another principal access to cover state.
    let media = Arc::new(rustok_media::MediaService::new(
        db.clone(),
        rustok_storage::StorageRuntime::in_memory(),
    ));
    let covers = rustok_forum::ForumAttachmentRelationService::new(db.clone(), media);
    let cover_scope = |security: SecurityContext| rustok_forum::ForumTopicCoverScope {
        context: PortContext::new(
            tenant_id.to_string(),
            PortActor::user(security.user_id.unwrap().to_string()),
            "en",
            "forum-cover-author-test",
        )
        .with_deadline(std::time::Duration::from_secs(10)),
        security,
        settings: posting_cooldown::zero_cooldown_providers(),
        taxonomy: Arc::new(rustok_forum::NoopForumTaxonomyPort),
        audience_facts: None,
        own_images: None,
    };
    let author_cover = cover_scope(author.clone());
    let snapshot = covers
        .topic_cover_snapshot(&author_cover, topic.id, "en")
        .await
        .expect("the visible author can read the cover editor");
    assert_eq!(snapshot.media_id, None);
    for actor in [non_author.clone(), revoked.clone()] {
        assert!(
            covers
                .topic_cover_snapshot(&cover_scope(actor), topic.id, "en")
                .await
                .is_err(),
            "another user or revoked permissions cannot read cover editor state"
        );
    }
    let stale = covers
        .set_topic_cover(
            &author_cover,
            topic.id,
            "en",
            rustok_forum::ForumTopicCoverEdit {
                media_id: None,
                expected_source_revision: snapshot.source_revision + 1,
                expected_relation_revision: snapshot.relation_revision,
            },
        )
        .await;
    assert!(matches!(
        stale,
        Err(ForumError::AttachmentSourceRevisionConflict { .. })
    ));
    let reply = reply_service
        .create(
            storage,
            non_author.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Accepted answer"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    for actor in [non_author.clone(), revoked.clone()] {
        let error = moderation_service
            .mark_solution(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic.id,
                reply.id,
                actor,
            )
            .await
            .expect_err("wrong actor or revoked role must not mark a solution");
        assert!(matches!(error, ForumError::Forbidden(_)));
    }
    let unchanged = topic_service
        .get(storage, author.clone(), topic.id, "en")
        .await
        .expect("topic should load after refusing unauthorized writes");
    assert_eq!(unchanged.solution_reply_id, None);

    moderation_service
        .mark_solution(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            reply.id,
            author.clone(),
        )
        .await
        .expect("the topic author can mark the solution");

    for actor in [non_author, revoked] {
        let error = moderation_service
            .clear_solution(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic.id,
                actor,
            )
            .await
            .expect_err("wrong actor or revoked role must not clear a solution");
        assert!(matches!(error, ForumError::Forbidden(_)));
    }

    let topic_after_mark = topic_service
        .get(storage, author.clone(), topic.id, "en")
        .await
        .expect("topic should load");
    assert_eq!(topic_after_mark.solution_reply_id, Some(reply.id));

    let page = topic_service
        .list(
            storage,
            author.clone(),
            ListTopicsFilter {
                search: None,
                order: Default::default(),
                solved_only: false,
                tag_id: None,
                category_id: Some(category.id),
                status: None,
                locale: Some("en".to_string()),
                after: None,
                per_page: 20,
            },
        )
        .await
        .expect("topic list should load");
    let topics = page.items;
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].solution_reply_id, Some(reply.id));

    let reply_after_mark = reply_service
        .get(storage, author.clone(), reply.id, "en")
        .await
        .expect("reply should load");
    assert!(reply_after_mark.is_solution);

    let replies_page = reply_service
        .list_response_for_topic_with_locale_fallback(
            storage,
            author.clone(),
            topic.id,
            ListRepliesFilter {
                locale: Some("en".to_string()),
                after: None,
                per_page: 20,
            },
            Some("en"),
        )
        .await
        .expect("reply list should load");
    assert!(replies_page.next_cursor.is_none());
    assert_eq!(replies_page.items.len(), 1);
    assert!(replies_page.items[0].is_solution);

    let context = || {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(author_id.to_string()),
            "en",
            "solution-compare-and-clear",
        )
    };
    let replacement = reply_service
        .create(
            storage,
            author.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Replacement answer"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("replacement reply should be created");
    moderation_service
        .mark_solution(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            replacement.id,
            author.clone(),
        )
        .await
        .expect("another view can replace the solution");

    let mut foreign_context = context();
    foreign_context.tenant_id = Uuid::new_v4().to_string();
    assert!(matches!(
        moderation_service
            .clear_solution_if_current_with_audience_context(
                storage,
                topic.id,
                replacement.id,
                author.clone(),
                foreign_context,
            )
            .await,
        Err(ForumError::Validation(_))
    ));
    let mut foreign_actor = context();
    foreign_actor.actor = PortActor::user(Uuid::new_v4().to_string());
    assert!(matches!(
        moderation_service
            .mark_solution_with_audience_context(
                storage,
                topic.id,
                reply.id,
                author.clone(),
                foreign_actor,
            )
            .await,
        Err(ForumError::Validation(_))
    ));
    let stale_clear = moderation_service
        .clear_solution_if_current_with_audience_context(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            reply.id,
            author.clone(),
            context(),
        )
        .await
        .expect("stale clear is acknowledged without removing the replacement");
    assert!(!stale_clear);
    let after_stale_clear = topic_service
        .get(storage, author.clone(), topic.id, "en")
        .await
        .expect("topic should load after stale clear");
    assert_eq!(after_stale_clear.solution_reply_id, Some(replacement.id));
    let cleared = moderation_service
        .clear_solution_if_current_with_audience_context(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            replacement.id,
            author.clone(),
            context(),
        )
        .await
        .expect("the topic author can clear the answer they saw");
    assert!(cleared);

    let topic_after_clear = topic_service
        .get(storage, author.clone(), topic.id, "en")
        .await
        .expect("topic should load after clear");
    assert_eq!(topic_after_clear.solution_reply_id, None);

    let reply_after_clear = reply_service
        .get(storage, author, replacement.id, "en")
        .await
        .expect("reply should load after clear");
    assert!(!reply_after_clear.is_solution);
}

#[tokio::test]
async fn pending_reply_cannot_be_marked_as_solution() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply_service = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let moderation_service = ModerationService::new(db, event_bus);

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let manager = SecurityContext::new(UserRole::Manager, Some(Uuid::new_v4()));
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let category = create_category(&category_service, tenant_id, admin, true).await;
    let topic = topic_service
        .create(
            storage,
            customer.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Pending reply topic".to_string(),
                slug: Some("pending-reply-topic".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");
    let reply = reply_service
        .create(
            storage,
            customer,
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Pending reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    let err = moderation_service
        .mark_solution(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            reply.id,
            manager,
        )
        .await
        .expect_err("pending reply must not become a solution");

    assert!(matches!(err, ForumError::Validation(_)));
}
