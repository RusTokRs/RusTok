#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::entities::forum_topic_revision;
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumModule,
    ForumReadModelService, ForumTopicReadStateService, MarkForumTopicReadInput, ModerationService,
    ReplyService, TopicService, TopicUnreadCursorQuery, UpdateTopicInput,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait,
    QueryFilter, QueryOrder,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db_url = format!(
        "sqlite:file:forum_topic_unread_projection_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(db_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("forum topic unread sqlite database should connect");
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
        .expect("Flex generation prerequisite");
    for migration in ForumModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("forum migration should apply");
    }
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus, Uuid::new_v4())
}

async fn create_topic(
    topics: &TopicService,
    tenant_id: Uuid,
    category_id: Uuid,
    author: SecurityContext,
    title: &str,
) -> Uuid {
    topics
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            author,
            CreateTopicInput {
                locale: "en".into(),
                category_id,
                title: title.into(),
                slug: Some(title.to_ascii_lowercase().replace(' ', "-")),
                body: rustok_api::RichTextDocument::single_paragraph(format!("{title} body")),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created")
        .id
}

#[tokio::test]
async fn unread_projection_is_bounded_visibility_aware_and_cursor_correct() {
    let (db, event_bus, tenant_id) = setup().await;
    let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let reader = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let anonymous = SecurityContext::new(UserRole::Customer, None);

    let category = CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            author.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Unread projection".into(),
                slug: "unread-projection".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let moderation = ModerationService::new(db.clone(), event_bus);
    let read_state = ForumTopicReadStateService::new(db.clone());
    let projection = ForumReadModelService::new(db.clone());

    let unseen_topic = create_topic(
        &topics,
        tenant_id,
        category.id,
        author.clone(),
        "Unseen topic",
    )
    .await;

    let reply_topic = create_topic(
        &topics,
        tenant_id,
        category.id,
        author.clone(),
        "Reply topic",
    )
    .await;
    replies
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reader.clone(),
            reply_topic,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("First approved reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("first reply should be created");
    let second_reply = replies
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reader.clone(),
            reply_topic,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Second approved reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("second reply should be created");
    read_state
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply_topic,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: 0,
            },
        )
        .await
        .expect("reader should persist the first reply position");

    let revision_topic = create_topic(
        &topics,
        tenant_id,
        category.id,
        author.clone(),
        "Revision topic",
    )
    .await;
    replies
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reader.clone(),
            revision_topic,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Read before edit"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("revision topic reply should be created");
    read_state
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            revision_topic,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: 0,
            },
        )
        .await
        .expect("revision topic should initially be fully read");
    topics
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            revision_topic,
            author.clone(),
            UpdateTopicInput {
                locale: "en".into(),
                title: Some("Revision topic updated".into()),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Updated after the reader opened the topic",
                )),
                metadata: None,
                tags: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("topic edit should create an immutable revision");
    let latest_revision = forum_topic_revision::Entity::find()
        .filter(forum_topic_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_topic_revision::Column::TopicId.eq(revision_topic))
        .order_by_desc(forum_topic_revision::Column::Id)
        .one(&db)
        .await
        .expect("revision query should succeed")
        .expect("topic edit should record a revision")
        .id;

    let all = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                limit: Some(20),
                ..Default::default()
            },
        )
        .await
        .expect("unread projection should load");
    let by_id = all
        .items
        .iter()
        .map(|item| (item.topic.id, item))
        .collect::<HashMap<_, _>>();

    let unseen = by_id
        .get(&unseen_topic)
        .expect("unseen topic should project");
    assert!(!unseen.read_state_explicit);
    assert_eq!(unseen.unread_count, 0);
    assert!(!unseen.has_unread_topic_revision);
    assert!(
        unseen.is_unread,
        "an unseen topic is unread even without replies"
    );

    let reply_unread = by_id.get(&reply_topic).expect("reply topic should project");
    assert!(reply_unread.read_state_explicit);
    assert_eq!(reply_unread.last_read_position, 1);
    assert_eq!(reply_unread.unread_count, 1);
    assert!(!reply_unread.has_unread_topic_revision);
    assert!(reply_unread.is_unread);

    let revision_unread = by_id
        .get(&revision_topic)
        .expect("revision topic should project");
    assert!(revision_unread.read_state_explicit);
    assert_eq!(revision_unread.unread_count, 0);
    assert!(revision_unread.has_unread_topic_revision);
    assert!(revision_unread.is_unread);

    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            second_reply.id,
            reply_topic,
            author.clone(),
        )
        .await
        .expect("moderator should hide the unread reply");
    let after_hide = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                limit: Some(20),
                ..Default::default()
            },
        )
        .await
        .expect("projection after hide should load");
    let hidden_summary = after_hide
        .items
        .iter()
        .find(|item| item.topic.id == reply_topic)
        .expect("reply topic should remain visible");
    assert_eq!(hidden_summary.unread_count, 0);
    assert!(
        !hidden_summary.is_unread,
        "hidden replies must not inflate unread state"
    );

    let first_page = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                limit: Some(1),
                unread_only: true,
                ..Default::default()
            },
        )
        .await
        .expect("first unread page should load");
    assert_eq!(first_page.items.len(), 1);
    assert!(first_page.has_more);
    let second_page = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                cursor: first_page.next_cursor.clone(),
                category_id: Some(category.id),
                limit: Some(1),
                unread_only: true,
                ..Default::default()
            },
        )
        .await
        .expect("second unread page should load");
    assert_eq!(second_page.items.len(), 1);
    assert!(!second_page.has_more);
    let unread_ids = first_page
        .items
        .iter()
        .chain(second_page.items.iter())
        .map(|item| item.topic.id)
        .collect::<HashSet<_>>();
    assert_eq!(unread_ids, HashSet::from([unseen_topic, revision_topic]));

    read_state
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            unseen_topic,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 0,
                last_read_revision: 0,
            },
        )
        .await
        .expect("opening an empty topic should persist explicit zero state");
    read_state
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            revision_topic,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: latest_revision,
            },
        )
        .await
        .expect("reader should advance to the latest topic revision");
    let empty = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                unread_only: true,
                ..Default::default()
            },
        )
        .await
        .expect("fully read projection should load");
    assert!(empty.items.is_empty());
    assert!(!empty.has_more);
    assert_eq!(empty.next_cursor, None);

    let anonymous_result = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            anonymous,
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                ..Default::default()
            },
        )
        .await;
    assert!(
        anonymous_result.is_err(),
        "personal unread projection must require an authenticated user"
    );
}

#[tokio::test]
async fn late_approval_below_read_position_becomes_unread() {
    let (db, event_bus, tenant_id) = setup().await;
    let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let reader = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let category = CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            author.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Moderated unread".into(),
                slug: "moderated-unread".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: true,
            },
        )
        .await
        .expect("moderated category should be created");
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let topic_id = create_topic(
        &topics,
        tenant_id,
        category.id,
        author.clone(),
        "Late approval topic",
    )
    .await;
    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let first_pending = replies
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reader.clone(),
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Pending position one"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("first pending reply should be created");
    let second_pending = replies
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reader.clone(),
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Pending position two"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("second pending reply should be created");
    assert_eq!(first_pending.status, "pending");
    assert_eq!(second_pending.status, "pending");

    let moderation = ModerationService::new(db.clone(), event_bus);
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            second_pending.id,
            topic_id,
            author.clone(),
        )
        .await
        .expect("position two should be approved first");
    ForumTopicReadStateService::new(db.clone())
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 2,
                last_read_revision: 0,
            },
        )
        .await
        .expect("reader should record approved position two");

    let projection = ForumReadModelService::new(db.clone());
    let before_late_approval = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader.clone(),
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                unread_only: true,
                ..Default::default()
            },
        )
        .await
        .expect("unread projection before late approval should load");
    assert!(before_late_approval.items.is_empty());

    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            first_pending.id,
            topic_id,
            author,
        )
        .await
        .expect("position one should be approved after the read snapshot");
    let after_late_approval = projection
        .list_topics_with_unread(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader,
            TopicUnreadCursorQuery {
                category_id: Some(category.id),
                unread_only: true,
                ..Default::default()
            },
        )
        .await
        .expect("unread projection after late approval should load");
    assert_eq!(after_late_approval.items.len(), 1);
    let item = &after_late_approval.items[0];
    assert_eq!(item.topic.id, topic_id);
    assert_eq!(item.last_read_position, 2);
    assert_eq!(item.unread_count, 1);
    assert!(item.is_unread);
}
