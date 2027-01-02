#[path = "support/forum_public_settings.rs"]
mod forum_public_settings;

#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{Permission, PortActor, PortCallPolicy, PortContext, PortError};
use rustok_core::{MigrationSource, ModuleRegistry, SecurityContext, UserRole};
use rustok_forum::entities::{forum_domain_event, forum_relation_revision, forum_user_mention};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumAudienceConstraints, ForumModule, ForumNotificationRecipientContextPort,
    ForumNotificationRecipientContextRequest, ForumSubscriptionLevel,
    ForumTopicAudiencePolicyService, ReplyService, SetForumTopicAudiencePolicyInput,
    SharedForumNotificationRecipientContextPort, SubscriptionService, TopicService,
    UpdateForumSubscriptionInput,
};
use rustok_notifications::NotificationsModule;
use rustok_notifications::{
    AuthorizeNotificationCandidateRequest, DescribeNotificationRequest, NotificationSourceEventRef,
    ResolveNotificationAudienceRequest, materialize_notification_source_registry,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait,
    QueryFilter, QueryOrder,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[derive(Clone)]
struct StaticRecipientContextPort {
    customer_id: Uuid,
    manager_id: Uuid,
    topic_read: Arc<AtomicBool>,
    reply_read: Arc<AtomicBool>,
}

#[async_trait]
impl ForumNotificationRecipientContextPort for StaticRecipientContextPort {
    async fn resolve_forum_notification_recipient_context(
        &self,
        context: PortContext,
        request: ForumNotificationRecipientContextRequest,
    ) -> Result<PortContext, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.tenant_id != request.tenant_id.to_string() {
            return Err(PortError::validation(
                "forum.notification_recipient_context.test_tenant_mismatch",
                "Forum notification recipient tenant does not match",
            ));
        }
        let role = if request.recipient_id == self.customer_id {
            "customer"
        } else if request.recipient_id == self.manager_id {
            "manager"
        } else {
            return Err(PortError::not_found(
                "forum.notification_recipient_context.test_recipient_unavailable",
                "Forum notification recipient is unavailable",
            ));
        };

        let mut recipient = PortContext::new(
            request.tenant_id.to_string(),
            PortActor::user(request.recipient_id.to_string()),
            context.locale.clone(),
            context.correlation_id.clone(),
        )
        .with_role(role)
        .with_claim(Permission::USERS_READ.to_string());
        if self.topic_read.load(Ordering::SeqCst) {
            recipient = recipient.with_claim(Permission::FORUM_TOPICS_READ.to_string());
        }
        if self.reply_read.load(Ordering::SeqCst) {
            recipient = recipient.with_claim(Permission::FORUM_REPLIES_READ.to_string());
        }
        recipient.channel = context.channel;
        recipient.causation_id = context.causation_id;
        recipient.traceparent = context.traceparent;
        recipient.deadline_ms = context.deadline_ms;
        Ok(recipient)
    }
}

#[tokio::test]
async fn mention_description_and_audience_use_the_exact_recipient_for_topics_and_replies() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let customer_id = Uuid::new_v4();
    let manager_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(author_id));

    let category = CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Exact mention audience".into(),
                slug: "exact-mention-audience".into(),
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
    let topic = TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Recipient-specific mention".into(),
                slug: Some("recipient-specific-mention".into()),
                body: rustok_api::RichTextDocument::single_paragraph(
                    "Mention notification visibility must follow the exact recipient.",
                ),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");
    let reply = ReplyService::new(db.clone(), event_bus)
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply mention target"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    ForumTopicAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: role_only(UserRole::Customer),
            },
        )
        .await
        .expect("topic audience should narrow to customers");

    let topic_customer_event =
        seed_user_mention_event(&db, tenant_id, author_id, "topic", topic.id, customer_id).await;
    let reply_customer_event =
        seed_user_mention_event(&db, tenant_id, author_id, "reply", reply.id, customer_id).await;
    let topic_manager_event =
        seed_user_mention_event(&db, tenant_id, author_id, "topic", topic.id, manager_id).await;

    let registry = ModuleRegistry::new()
        .register(NotificationsModule)
        .register(ForumModule);
    let mut extensions = registry
        .build_runtime_extensions()
        .expect("Notifications and Forum runtime extensions should initialize");
    let topic_read = Arc::new(AtomicBool::new(true));
    let reply_read = Arc::new(AtomicBool::new(true));
    let recipient_port: SharedForumNotificationRecipientContextPort =
        Arc::new(StaticRecipientContextPort {
            customer_id,
            manager_id,
            topic_read: topic_read.clone(),
            reply_read: reply_read.clone(),
        });
    extensions.insert(recipient_port);
    let host = extensions.apply_to_host_runtime(
        rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(rustok_distribution::in_process_forum_taxonomy_port(
                db.clone(),
            ))
            .with_shared_value(forum_public_settings::default_settings_reader()),
    );
    let providers = materialize_notification_source_registry(&mut extensions, &host)
        .expect("Forum source factory should consume the recipient capability");
    let provider = providers
        .get_by_str("forum")
        .expect("Forum source should be discoverable");

    let topic_customer_ref = source_event_ref(tenant_id, &topic_customer_event);
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("the visible mention should resolve"),
        Some(topic_customer_event.created_at.timestamp_micros()),
    );
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), manager_id)
            .await
            .expect("a mismatched recipient should be refused"),
        None,
    );
    let topic_descriptor = provider
        .describe_event(DescribeNotificationRequest {
            event: topic_customer_ref.clone(),
        })
        .await
        .expect("customer topic mention description should complete")
        .expect("customer topic mention should be describable");
    assert_eq!(topic_descriptor.target.kind.as_str(), "forum.topic");
    let topic_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_customer_ref.clone(),
            descriptor: topic_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("customer topic mention audience should resolve");
    assert_eq!(topic_page.recipients().len(), 1);
    assert_eq!(topic_page.recipients()[0].recipient_id, customer_id);
    assert!(topic_page.is_complete());

    let reply_customer_ref = source_event_ref(tenant_id, &reply_customer_event);
    let reply_descriptor = provider
        .describe_event(DescribeNotificationRequest {
            event: reply_customer_ref.clone(),
        })
        .await
        .expect("customer reply mention description should complete")
        .expect("customer reply mention should be describable");
    assert_eq!(reply_descriptor.target.kind.as_str(), "forum.reply");
    let reply_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: reply_customer_ref.clone(),
            descriptor: reply_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("customer reply mention audience should resolve");
    assert_eq!(reply_page.recipients().len(), 1);
    assert_eq!(reply_page.recipients()[0].recipient_id, customer_id);
    assert!(reply_page.is_complete());

    let subscriptions = SubscriptionService::new(db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(db.clone()),
    );
    let customer = SecurityContext::new(UserRole::Customer, Some(customer_id));
    let context = || {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(customer_id.to_string()),
            "en",
            "forum-mention-subscription-test",
        )
    };
    let input = |level, notify_mentions, revision| UpdateForumSubscriptionInput {
        level,
        notify_mentions,
        notify_replies: None,
        notify_new_topics: None,
        digest_mode: None,
        expected_revision: Some(revision),
    };
    subscriptions
        .update_category_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            category.id,
            customer.clone(),
            context(),
            input(ForumSubscriptionLevel::Muted, None, 0),
        )
        .await
        .expect("category mute should be stored");

    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: topic_customer_ref.clone(),
            })
            .await
            .expect("muted mention description")
            .is_none()
    );
    let muted_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: reply_customer_ref.clone(),
            descriptor: reply_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("stale descriptor should recheck category mute");
    assert!(muted_page.recipients().is_empty());
    assert!(muted_page.is_complete());
    assert_eq!(
        provider
            .visible_mention_occurred_at(reply_customer_ref.clone(), customer_id)
            .await
            .expect("delivery should recheck category mute"),
        None,
    );

    let tracking = subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            customer.clone(),
            context(),
            input(ForumSubscriptionLevel::Tracking, None, 0),
        )
        .await
        .expect("explicit topic preference should override category");
    assert_eq!(
        provider
            .visible_mention_occurred_at(reply_customer_ref.clone(), customer_id)
            .await
            .expect("tracking should allow direct mentions despite disabled digest"),
        Some(reply_customer_event.created_at.timestamp_micros()),
    );

    let disabled = subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            customer.clone(),
            context(),
            input(
                ForumSubscriptionLevel::Normal,
                Some(false),
                tracking.revision,
            ),
        )
        .await
        .expect("explicit mention opt-out should be stored");
    for (event, descriptor) in [
        (topic_customer_ref.clone(), topic_descriptor.clone()),
        (reply_customer_ref.clone(), reply_descriptor.clone()),
    ] {
        let page = provider
            .resolve_audience(ResolveNotificationAudienceRequest {
                event: event.clone(),
                descriptor,
                cursor: None,
                limit: 1,
            })
            .await
            .expect("mention audience must recheck the topic opt-out");
        assert!(page.recipients().is_empty());
        assert!(page.is_complete());
        assert_eq!(
            provider
                .visible_mention_occurred_at(event, customer_id)
                .await
                .expect("delivery must recheck the topic opt-out"),
            None,
        );
    }

    subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            customer,
            context(),
            input(
                ForumSubscriptionLevel::Normal,
                Some(true),
                disabled.revision,
            ),
        )
        .await
        .expect("mention opt-in should restore delivery eligibility");

    reply_read.store(false, Ordering::SeqCst);
    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: reply_customer_ref.clone(),
            })
            .await
            .expect("revoked reply Read should refuse description")
            .is_none()
    );
    let revoked_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: reply_customer_ref.clone(),
            descriptor: reply_descriptor,
            cursor: None,
            limit: 1,
        })
        .await
        .expect("stale descriptor should not grant revoked reply Read");
    assert!(revoked_page.recipients().is_empty());
    assert!(revoked_page.is_complete());
    assert_eq!(
        provider
            .visible_mention_occurred_at(reply_customer_ref, customer_id)
            .await
            .expect("mention delivery must recheck reply Read"),
        None,
    );
    reply_read.store(true, Ordering::SeqCst);

    topic_read.store(false, Ordering::SeqCst);
    let revoked_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_customer_ref.clone(),
            descriptor: topic_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("stale descriptor should not grant revoked topic Read");
    assert!(revoked_page.recipients().is_empty());
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("mention delivery must recheck topic Read"),
        None,
    );
    topic_read.store(true, Ordering::SeqCst);

    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: source_event_ref(tenant_id, &topic_manager_event),
            })
            .await
            .expect("manager topic mention description should fail closed")
            .is_none()
    );

    ForumTopicAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: role_only(UserRole::Manager),
            },
        )
        .await
        .expect("topic audience should narrow away from the customer");
    let stale_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_customer_ref.clone(),
            descriptor: topic_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("stale customer mention descriptor should be rechecked");
    assert!(stale_page.recipients().is_empty());
    assert!(stale_page.is_complete());
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("delivery must recheck the current audience"),
        None,
    );

    ForumTopicAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin,
            SetForumTopicAudiencePolicyInput {
                constraints: role_only(UserRole::Customer),
            },
        )
        .await
        .expect("restore the customer's audience");

    // An ordinary content revision can inherit the previous projection.
    // The historical event remains eligible when the mention is retained.
    append_mention_revision(&db, tenant_id, topic.id, "unmaterialized".to_string()).await;
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("retained mention remains eligible"),
        Some(topic_customer_event.created_at.timestamp_micros()),
    );

    let candidate = AuthorizeNotificationCandidateRequest {
        tenant_id,
        recipient_id: customer_id,
        source_event_id: topic_customer_ref.event_id(),
        source_revision: topic_customer_ref.source_revision(),
        descriptor: topic_descriptor.clone(),
    };
    assert!(
        provider
            .authorize_candidate(candidate.clone())
            .await
            .expect("retained candidate")
    );

    // A materialized empty projection represents removal of all mentions.
    append_mention_revision(&db, tenant_id, topic.id, "1".repeat(64)).await;
    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: topic_customer_ref.clone(),
            })
            .await
            .expect("historical mention still has valid provenance")
            .is_none()
    );
    let removed = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_customer_ref.clone(),
            descriptor: topic_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("removed mention settles without delivery");
    assert!(removed.recipients().is_empty());
    assert!(removed.is_complete());
    assert!(
        !provider
            .authorize_candidate(candidate.clone())
            .await
            .expect("removed candidate")
    );
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("removed mention delivery eligibility"),
        None,
    );

    append_mention_revision(&db, tenant_id, topic.id, "2".repeat(64)).await;
    let readded =
        seed_user_mention_event(&db, tenant_id, author_id, "topic", topic.id, customer_id).await;
    assert_eq!(
        provider
            .visible_mention_occurred_at(source_event_ref(tenant_id, &readded), customer_id)
            .await
            .expect("new mention is independently eligible"),
        Some(readded.created_at.timestamp_micros()),
    );
    assert_eq!(
        provider
            .visible_mention_occurred_at(topic_customer_ref.clone(), customer_id)
            .await
            .expect("old mention must not revive after re-addition"),
        None,
    );
    assert!(
        !provider
            .authorize_candidate(candidate)
            .await
            .expect("old candidate must not revive")
    );
    let old_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_customer_ref,
            descriptor: topic_descriptor,
            cursor: None,
            limit: 1,
        })
        .await
        .expect("old fanout must not revive");
    assert!(old_page.recipients().is_empty());
    assert!(old_page.is_complete());
}

async fn append_mention_revision(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    topic_id: Uuid,
    fingerprint: String,
) {
    forum_relation_revision::ActiveModel {
        revision_id: NotSet,
        tenant_id: Set(tenant_id),
        target_kind: Set("topic".to_string()),
        target_id: Set(topic_id),
        locale: Set("en".to_string()),
        projection_fingerprint: Set(fingerprint),
        created_at: Set(Utc::now().into()),
    }
    .insert(db)
    .await
    .expect("append exact topic relation revision");
}

fn role_only(role: UserRole) -> ForumAudienceConstraints {
    ForumAudienceConstraints {
        roles_any: vec![role],
        ..ForumAudienceConstraints::default()
    }
}

fn source_event_ref(
    tenant_id: Uuid,
    event: &forum_domain_event::Model,
) -> NotificationSourceEventRef {
    NotificationSourceEventRef::new(
        tenant_id,
        event.event_id,
        "forum".try_into().expect("source slug"),
        event.event_type.clone().try_into().expect("event type"),
        u64::try_from(event.sequence_no).expect("event sequence should be positive"),
    )
    .expect("source event reference")
}

async fn seed_user_mention_event(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    source_kind: &str,
    source_id: Uuid,
    mentioned_user_id: Uuid,
) -> forum_domain_event::Model {
    let revision = ensure_relation_revision(db, tenant_id, source_kind, source_id).await;
    forum_user_mention::ActiveModel {
        tenant_id: Set(tenant_id),
        source_kind: Set(source_kind.to_string()),
        source_id: Set(source_id),
        source_locale: Set("en".to_string()),
        source_revision_id: Set(revision.revision_id),
        mentioned_user_id: Set(mentioned_user_id),
        handle_snapshot: Set(format!(
            "member_{}",
            &mentioned_user_id.simple().to_string()[..12]
        )),
        created_at: Set(Utc::now().into()),
    }
    .insert(db)
    .await
    .expect("user mention relation should persist");

    use sea_orm::TransactionTrait;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let txn = db.begin().await.expect("journal transaction");
    let event_id = Uuid::new_v4();
    storage
        .insert_generated_on::<forum_domain_event::Entity>(
            &txn,
            forum_domain_event::ActiveModel {
                sequence_no: NotSet,
                event_id: Set(event_id),
                aggregate_type: Set(source_kind.to_string()),
                aggregate_id: Set(source_id),
                event_type: Set("forum.mention.user_added".to_string()),
                schema_version: Set(1),
                actor_id: Set(Some(actor_id)),
                payload: Set(serde_json::json!({
                    "source_kind": source_kind,
                    "source_id": source_id,
                    "source_revision_id": revision.revision_id,
                    "source_locale": "en",
                    "mentioned_user_id": mentioned_user_id,
                })),
                created_at: Set(Utc::now().into()),
            },
        )
        .await
        .expect("user mention event should persist");
    txn.commit().await.expect("commit journal event");
    storage
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventId.eq(event_id))
        .one(db)
        .await
        .expect("read journal event")
        .expect("user mention event should exist")
}

async fn ensure_relation_revision(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    source_kind: &str,
    source_id: Uuid,
) -> forum_relation_revision::Model {
    if let Some(revision) = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(source_kind))
        .filter(forum_relation_revision::Column::TargetId.eq(source_id))
        .filter(forum_relation_revision::Column::Locale.eq("en"))
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(db)
        .await
        .expect("relation revision query should succeed")
    {
        return revision;
    }

    forum_relation_revision::ActiveModel {
        revision_id: NotSet,
        tenant_id: Set(tenant_id),
        target_kind: Set(source_kind.to_string()),
        target_id: Set(source_id),
        locale: Set("en".to_string()),
        projection_fingerprint: Set("notification-recipient-mention-test".to_string()),
        created_at: Set(Utc::now().into()),
    }
    .insert(db)
    .await
    .expect("relation revision fixture should persist")
}

async fn setup() -> (DatabaseConnection, TransactionalEventBus) {
    let url = format!(
        "sqlite:file:forum_notification_recipient_mention_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("notification recipient mention database should connect");
    let manager = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("outbox migration should apply");
    }
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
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
    flex::cache_generation::create_field_definition_cache_generation_table(&manager)
        .await
        .expect("Flex generation prerequisite");
    for migration in ForumModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("forum migration should apply");
    }
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus)
}
