#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::Arc;

use rustok_api::{PortActor, PortContext};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::entities::forum_domain_event;
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumDigestMode,
    ForumModule, ForumSubscriptionLevel, ReplyService, SubscriptionService, TopicService,
    UpdateForumSubscriptionInput, UpdateForumSubscriptionPolicyInput,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend,
    QueryFilter, QueryOrder, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db_url = format!(
        "sqlite:file:forum_subscription_levels_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(db_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("forum subscription sqlite database should connect");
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

#[tokio::test]
async fn subscription_levels_policy_auto_subscribe_and_events_are_consistent() {
    let (db, event_bus, tenant_id) = setup().await;
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply_service = ReplyService::new(db.clone(), event_bus)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let subscriptions = SubscriptionService::new(db.clone());

    let author_id = Uuid::new_v4();
    let participant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(author_id));
    let participant = SecurityContext::new(UserRole::Customer, Some(participant_id));

    let category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "General".into(),
                slug: "general".into(),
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

    let topic = topic_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Subscription levels".into(),
                slug: Some("subscription-levels".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");

    // A clear on a missing target and a clear with no explicit subscription
    // must both succeed without inserting a subscription or a broken FK lock.
    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Uuid::new_v4(),
            participant.clone(),
        )
        .await
        .expect("missing topic clear must be a blind no-op");
    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            participant.clone(),
        )
        .await
        .expect("implicit subscription clear must be a no-op");
    let implicit = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            participant.clone(),
            write_context(tenant_id, &participant),
        )
        .await
        .expect("implicit settings should load");
    assert!(!implicit.explicit);
    assert_eq!(implicit.revision, 0);

    let author_settings = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
        )
        .await
        .expect("author settings should load");
    assert_eq!(author_settings.level, ForumSubscriptionLevel::Watching);
    assert!(author_settings.explicit);
    assert_eq!(author_settings.revision, 1);

    let muted = subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
            UpdateForumSubscriptionInput {
                level: ForumSubscriptionLevel::Muted,
                notify_mentions: Some(true),
                notify_replies: Some(true),
                notify_new_topics: Some(true),
                digest_mode: Some(ForumDigestMode::Daily),
                expected_revision: Some(author_settings.revision),
            },
        )
        .await
        .expect("explicit mute should be stored");
    assert_eq!(muted.level, ForumSubscriptionLevel::Muted);
    assert!(!muted.notify_mentions);
    assert!(!muted.notify_replies);
    assert!(!muted.notify_new_topics);
    assert_eq!(muted.digest_mode, ForumDigestMode::Disabled);
    assert_eq!(muted.revision, 2);

    let stale = subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
            UpdateForumSubscriptionInput {
                level: ForumSubscriptionLevel::Watching,
                notify_mentions: None,
                notify_replies: None,
                notify_new_topics: None,
                digest_mode: None,
                expected_revision: Some(1),
            },
        )
        .await;
    assert!(stale.is_err(), "stale revision must be rejected");

    reply_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            participant.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Participating"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    let participant_settings = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            participant.clone(),
            write_context(tenant_id, &participant),
        )
        .await
        .expect("participant settings should load");
    assert_eq!(participant_settings.level, ForumSubscriptionLevel::Tracking);
    assert!(participant_settings.explicit);

    reply_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Muted author reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("muted author reply should be created");
    let still_muted = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
        )
        .await
        .expect("muted settings should remain");
    assert_eq!(still_muted.level, ForumSubscriptionLevel::Muted);
    assert_eq!(still_muted.revision, 2);

    let default_policy = subscriptions
        .get_policy(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
        )
        .await
        .expect("default policy should load");
    assert!(!default_policy.explicit);
    assert_eq!(default_policy.revision, 0);
    assert_eq!(
        default_policy.reply_participant_level,
        ForumSubscriptionLevel::Tracking
    );

    let policy = subscriptions
        .update_policy(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            UpdateForumSubscriptionPolicyInput {
                auto_subscribe_topic_authors: true,
                topic_author_level: ForumSubscriptionLevel::Tracking,
                auto_subscribe_reply_participants: false,
                reply_participant_level: ForumSubscriptionLevel::Tracking,
                expected_revision: Some(0),
            },
        )
        .await
        .expect("policy should update");
    assert!(policy.explicit);
    assert_eq!(policy.revision, 1);
    assert!(!policy.auto_subscribe_reply_participants);

    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            participant.clone(),
        )
        .await
        .expect("clear should restore normal");
    let normal = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            participant.clone(),
            write_context(tenant_id, &participant),
        )
        .await
        .expect("normal settings should load");
    assert_eq!(normal.level, ForumSubscriptionLevel::Normal);
    assert_eq!(normal.revision, 2);
    assert!(normal.explicit);

    let events = rustok_api::StorageScope::try_from(tenant_id)
        .unwrap()
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventType.eq("forum.subscription.changed"))
        .order_by_asc(forum_domain_event::Column::SequenceNo)
        .all(&db)
        .await
        .expect("subscription events should load");
    assert!(
        events.len() >= 4,
        "auto, mute, participant and clear events expected"
    );
    let mute_event = events
        .iter()
        .find(|event| {
            let target_match = event.payload["target_id"]
                .as_str()
                .map(|val| val == topic.id.to_string() || val == topic.id.simple().to_string())
                .unwrap_or(false);
            let user_match = event.payload["user_id"]
                .as_str()
                .map(|val| val == author_id.to_string() || val == author_id.simple().to_string())
                .unwrap_or(false);
            target_match && user_match && event.payload["level"].as_str() == Some("muted")
        })
        .expect("mute event should be present");
    assert_eq!(mute_event.schema_version, 1);
    assert_eq!(mute_event.payload["revision"], 2);
}

/// Builds the exact user port context used by vote and subscription writes in tests.
fn write_context(tenant_id: Uuid, security: &SecurityContext) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(security.user_id.unwrap_or_else(Uuid::nil).to_string()),
        "en",
        "test-audience-write",
    )
}

#[tokio::test]
async fn blind_clear_of_deleted_topic_preserves_explicit_normal_after_restore() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let author_id = Uuid::new_v4();
    let other_id = Uuid::new_v4();
    for user_id in [author_id, other_id] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
            vec![user_id.into(), tenant_id.into()],
        ))
        .await
        .expect("user fixture");
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(author_id));
    let category = CategoryService::new(db.clone())
        .create(
            storage,
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Archived clear".into(),
                slug: "archived-clear".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category");
    let topics = TopicService::new(db.clone(), event_bus)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let topic = topics
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Archived subscription".into(),
                slug: Some("archived-subscription".into()),
                body: rustok_api::RichTextDocument::single_paragraph(
                    "Subscription remains explicit",
                ),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic");
    let subscriptions = SubscriptionService::new(db.clone());
    let before = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
        )
        .await
        .expect("initial subscription");
    assert_eq!(before.level, ForumSubscriptionLevel::Watching);
    topics
        .delete(storage, topic.id, admin.clone())
        .await
        .expect("delete topic");

    // An ordinary update is still prohibited, as is moving a subscription
    // identity to a different user, even if the new preferences are Normal.
    for sql in [
        "UPDATE forum_topic_subscriptions SET level = 'watching', revision = revision + 1 WHERE tenant_id = ?1 AND topic_id = ?2 AND user_id = ?3",
        "UPDATE forum_topic_subscriptions SET user_id = ?4, level = 'normal', notify_mentions = 1, notify_replies = 0, notify_new_topics = 0, digest_mode = 'disabled', revision = revision + 1 WHERE tenant_id = ?1 AND topic_id = ?2 AND user_id = ?3",
    ] {
        let mut values = vec![tenant_id.into(), topic.id.into(), author_id.into()];
        if sql.contains("?4") {
            values.push(other_id.into());
        }
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                values,
            ))
            .await
            .is_err(),
            "archived non-clear update must fail"
        );
    }
    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            SecurityContext::new(UserRole::Customer, Some(other_id)),
        )
        .await
        .expect("absent row clear is a no-op");
    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
        )
        .await
        .expect("existing archived subscription must clear without reading the topic");
    topics
        .restore(storage, topic.id, admin.clone())
        .await
        .expect("restore topic");

    let restored = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
        )
        .await
        .expect("restored subscription");
    assert!(restored.explicit);
    assert_eq!(restored.level, ForumSubscriptionLevel::Normal);
    assert_eq!(restored.revision, before.revision + 1);
    assert_eq!(restored.created_at, before.created_at);
    assert_eq!(restored.last_notified_at, before.last_notified_at);
    assert!(restored.notify_mentions);
    assert!(!restored.notify_replies);
    assert!(!restored.notify_new_topics);
    assert_eq!(restored.digest_mode, ForumDigestMode::Disabled);
    let other = SecurityContext::new(UserRole::Customer, Some(other_id));
    let missing = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            other.clone(),
            write_context(tenant_id, &other),
        )
        .await
        .expect("no row should have been created by clear");
    assert!(!missing.explicit);
}
