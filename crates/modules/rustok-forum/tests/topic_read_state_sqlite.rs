#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::Arc;

use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::entities::{forum_topic_read_state, forum_topic_revision};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumModule,
    ForumTopicReadStateService, MarkForumTopicReadInput, ReplyService, TopicService,
    UpdateTopicInput,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db_url = format!(
        "sqlite:file:forum_topic_read_state_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(db_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("forum topic read state sqlite database should connect");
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

async fn create_topic_with_revision_and_two_public_replies(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    author: SecurityContext,
    reader: SecurityContext,
) -> Uuid {
    let category = CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            author.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Read tracking".into(),
                slug: "read-tracking".into(),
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
    let topic = topics
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            author.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Monotonic state".into(),
                slug: Some("monotonic-state".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");
    topics
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            author,
            UpdateTopicInput {
                locale: "en".into(),
                title: Some("Monotonic state updated".into()),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Updated body",
                )),
                metadata: None,
                tags: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("topic edit should create an immutable revision");

    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    for content in ["First", "Second"] {
        replies
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                reader.clone(),
                topic.id,
                CreateReplyInput {
                    locale: "en".into(),
                    content: rustok_api::RichTextDocument::single_paragraph(content),
                    parent_reply_id: None,
                },
            )
            .await
            .expect("public reply should be created");
    }
    topic.id
}

#[tokio::test]
async fn topic_read_state_is_bounded_authenticated_and_monotonic() {
    let (db, event_bus, tenant_id) = setup().await;
    let author_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    let author = SecurityContext::new(UserRole::Admin, Some(author_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let anonymous = SecurityContext::new(UserRole::Customer, None);
    let topic_id = create_topic_with_revision_and_two_public_replies(
        &db,
        &event_bus,
        tenant_id,
        author,
        reader.clone(),
    )
    .await;
    let latest_topic_revision = forum_topic_revision::Entity::find()
        .filter(forum_topic_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_topic_revision::Column::TopicId.eq(topic_id))
        .order_by_desc(forum_topic_revision::Column::Id)
        .one(&db)
        .await
        .expect("latest topic revision query should succeed")
        .expect("topic edit should record a revision")
        .id;
    let service = ForumTopicReadStateService::new(db.clone());

    let anonymous_state = service
        .get_topic_read_state(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            anonymous.clone(),
        )
        .await
        .expect("anonymous read state should be implicit");
    assert!(!anonymous_state.explicit);
    assert_eq!(anonymous_state.user_id, None);
    assert_eq!(anonymous_state.last_read_position, 0);

    let anonymous_write = service
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            anonymous,
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: 0,
            },
        )
        .await;
    assert!(
        anonymous_write.is_err(),
        "anonymous views must not create read rows"
    );
    assert_eq!(
        forum_topic_read_state::Entity::find()
            .filter(
                rustok_api::StorageScope::try_from(tenant_id)
                    .unwrap()
                    .predicate::<forum_topic_read_state::Entity>()
            )
            .filter(forum_topic_read_state::Column::TopicId.eq(topic_id))
            .count(&db)
            .await
            .expect("read state count should load"),
        0
    );

    let first = service
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: latest_topic_revision,
            },
        )
        .await
        .expect("first read state should persist");
    assert!(first.explicit);
    assert_eq!(first.last_read_position, 1);
    assert_eq!(first.last_read_revision, latest_topic_revision);

    let advanced = service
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
        .expect("read position should advance without regressing revision");
    assert_eq!(advanced.last_read_position, 2);
    assert_eq!(advanced.last_read_revision, latest_topic_revision);
    assert_eq!(advanced.updated_at, first.updated_at);

    let regressed_input = service
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 1,
                last_read_revision: 0,
            },
        )
        .await
        .expect("stale device progress should become a no-op");
    assert_eq!(regressed_input.last_read_position, 2);
    assert_eq!(regressed_input.last_read_revision, latest_topic_revision);
    assert_eq!(regressed_input.updated_at, advanced.updated_at);

    let future_position = service
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            reader.clone(),
            MarkForumTopicReadInput {
                last_read_position: 3,
                last_read_revision: latest_topic_revision,
            },
        )
        .await;
    assert!(
        future_position.is_err(),
        "future public positions must be rejected"
    );

    let future_revision = service
        .mark_topic_read(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            reader,
            MarkForumTopicReadInput {
                last_read_position: 2,
                last_read_revision: i64::MAX,
            },
        )
        .await;
    assert!(
        future_revision.is_err(),
        "future topic revisions must be rejected"
    );

    let direct_regression = forum_topic_read_state::Entity::update_many()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<forum_topic_read_state::Entity>(),
        )
        .filter(forum_topic_read_state::Column::TopicId.eq(topic_id))
        .filter(forum_topic_read_state::Column::UserId.eq(reader_id))
        .set(forum_topic_read_state::ActiveModel {
            last_read_position: Set(0),
            ..Default::default()
        })
        .exec(&db)
        .await;
    assert!(
        direct_regression.is_err(),
        "database guard must reject direct read-position regression"
    );
}
