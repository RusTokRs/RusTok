#[path = "support/notification_recipient.rs"]
mod notification_recipient;

#[path = "support/forum_public_settings.rs"]
mod forum_public_settings;

#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use rustok_api::{HostRuntimeContext, PortActor, PortContext};
use rustok_core::{MigrationSource, ModuleRegistry, SecurityContext, UserRole};
use rustok_forum::entities::{forum_domain_event, forum_relation_revision, forum_user_mention};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumModule,
    ForumSubscriptionLevel, ModerationService, ReplyService, SubscriptionService, TopicService,
    UpdateForumSubscriptionInput,
};
use rustok_notifications::NotificationsModule;
use rustok_notifications::{
    AuthorizeNotificationCandidateRequest, AuthorizeNotificationTargetRequest,
    DescribeNotificationRequest, NotificationAudienceCursor, NotificationOpenAuthorization,
    NotificationProviderError, NotificationSourceEventRef, NotificationSourceSlug,
    NotificationTargetKind, NotificationTargetRef, NotificationTypeKey,
    ResolveNotificationAudienceRequest, materialize_notification_source_registry,
    notification_source_factory_registry_from_extensions,
    notification_source_registry_from_extensions,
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

#[tokio::test]
async fn forum_topic_and_user_mention_sources_support_notifications_profiles() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let author_id = Uuid::new_v4();
    // Stable ordering makes the suppressed category row the first scanned row.
    let first_recipient = Uuid::from_u128(0x00000000000040008000000000000002);
    let second_recipient = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(author_id));

    let off_registry = ModuleRegistry::new().register(ForumModule);
    let off_extensions = off_registry
        .build_runtime_extensions()
        .expect("Forum runtime extensions should initialize");
    assert_eq!(
        notification_source_factory_registry_from_extensions(&off_extensions)
            .expect("Forum should publish its source factory")
            .len(),
        1
    );
    assert!(notification_source_registry_from_extensions(&off_extensions).is_none());

    let category = CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .create(
            storage,
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Notifications".into(),
                slug: "notifications".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created while notifications owner is absent");

    let subscriptions = SubscriptionService::new(db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(db.clone()),
    );
    for recipient_id in [first_recipient, second_recipient] {
        subscriptions
            .set_category_subscription(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                category.id,
                SecurityContext::new(UserRole::Customer, Some(recipient_id)),
                topic_subscription_context(
                    tenant_id,
                    &SecurityContext::new(UserRole::Customer, Some(recipient_id)),
                ),
            )
            .await
            .expect("category watcher should be stored");
    }

    let topic = TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Provider proof".into(),
                slug: Some("provider-proof".into()),
                body: rustok_api::RichTextDocument::single_paragraph(
                    "The Forum command remains independent from notifications.",
                ),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("topic creation must succeed in notifications-off profile");

    let topic_event = rustok_api::StorageScope::try_from(tenant_id)
        .unwrap()
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::EventType.eq("forum.topic.created"))
        .order_by_desc(forum_domain_event::Column::SequenceNo)
        .one(&db)
        .await
        .expect("forum event query should succeed")
        .expect("topic-created event should be journaled");
    let topic_source_event = source_event_ref(tenant_id, &topic_event);

    let on_registry = ModuleRegistry::new()
        .register(NotificationsModule)
        .register(ForumModule);
    let mut on_extensions = on_registry
        .build_runtime_extensions()
        .expect("Notifications and Forum runtime extensions should initialize");
    let host = on_extensions.apply_to_host_runtime(
        HostRuntimeContext::new(db.clone())
            .with_shared_value(rustok_distribution::in_process_forum_taxonomy_port(
                db.clone(),
            ))
            .with_shared_value(notification_recipient::recipient_port("customer"))
            .with_shared_value(forum_public_settings::default_settings_reader()),
    );
    let providers = materialize_notification_source_registry(&mut on_extensions, &host)
        .expect("Forum source factory should materialize");
    let provider = providers
        .get_by_str("forum")
        .expect("Forum source should be discoverable");
    let supported_types = provider
        .supported_types()
        .into_iter()
        .map(|event_type| event_type.into_string())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        supported_types,
        BTreeSet::from([
            "forum.mention.user_added".to_string(),
            "forum.topic.created".to_string(),
            "forum.topic.replied".to_string(),
        ])
    );

    let descriptor = provider
        .describe_event(DescribeNotificationRequest {
            event: topic_source_event.clone(),
        })
        .await
        .expect("topic event should be described")
        .expect("open public topic should be notifiable");
    assert_eq!(descriptor.notification_type.as_str(), "forum.topic.created");
    assert_eq!(descriptor.target.id, topic.id);
    let topic_id = topic.id.to_string();
    assert_eq!(
        descriptor.template_data.get("topic_id"),
        Some(topic_id.as_str())
    );

    // The same public source must not acquire an anonymous recipient when
    // the selected recipient capability is withdrawn.
    let mut withdrawn_extensions = on_registry.build_runtime_extensions().unwrap();
    let withdrawn_host = withdrawn_extensions.apply_to_host_runtime(
        HostRuntimeContext::new(db.clone())
            .with_shared_value(rustok_distribution::in_process_forum_taxonomy_port(
                db.clone(),
            ))
            .with_shared_value(forum_public_settings::default_settings_reader()),
    );
    let withdrawn_sources =
        materialize_notification_source_registry(&mut withdrawn_extensions, &withdrawn_host)
            .unwrap();
    let withdrawn = withdrawn_sources.get_by_str("forum").unwrap();
    let retryable_withdrawal = NotificationProviderError::CapabilityUnavailable { retryable: true };
    assert_eq!(
        withdrawn
            .describe_event(DescribeNotificationRequest {
                event: topic_source_event.clone()
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .resolve_audience(ResolveNotificationAudienceRequest {
                event: topic_source_event.clone(),
                descriptor: descriptor.clone(),
                cursor: None,
                limit: 1,
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .authorize_candidate(AuthorizeNotificationCandidateRequest {
                tenant_id,
                recipient_id: first_recipient,
                source_event_id: topic_source_event.event_id(),
                source_revision: topic_source_event.source_revision(),
                descriptor: descriptor.clone()
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .authorize_target_open(AuthorizeNotificationTargetRequest {
                tenant_id,
                recipient_id: first_recipient,
                target: descriptor.target.clone(),
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );

    let first_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_source_event.clone(),
            descriptor: descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("first audience page should resolve");
    assert_eq!(first_page.recipients().len(), 1);
    let cursor = first_page
        .next_cursor()
        .cloned()
        .expect("bounded first page should expose a cursor");
    let second_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: topic_source_event.clone(),
            descriptor: descriptor.clone(),
            cursor: Some(cursor),
            limit: 1,
        })
        .await
        .expect("second audience page should resolve");
    assert_eq!(second_page.recipients().len(), 1);
    assert!(second_page.is_complete());

    let recipients = first_page
        .recipients()
        .iter()
        .chain(second_page.recipients())
        .map(|candidate| candidate.recipient_id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        recipients,
        BTreeSet::from([first_recipient, second_recipient])
    );
    assert!(!recipients.contains(&author_id));

    let authorization = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id,
            recipient_id: first_recipient,
            target: descriptor.target.clone(),
        })
        .await
        .expect("target authorization should complete");
    match authorization {
        NotificationOpenAuthorization::Allowed { route } => assert_eq!(
            route.as_str(),
            format!("/modules/forum?category={}&topic={}", category.id, topic.id)
        ),
        NotificationOpenAuthorization::Unavailable => panic!("open topic should be available"),
    }

    let reply = ReplyService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            SecurityContext::new(UserRole::Customer, Some(second_recipient)),
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply fan-out proof"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be accepted in an unmoderated category");
    let reply_source_event = NotificationSourceEventRef::new(
        tenant_id,
        reply.id,
        NotificationSourceSlug::new("forum").expect("forum source slug"),
        NotificationTypeKey::new("forum.topic.replied").expect("reply notification type"),
        1,
    )
    .expect("reply source event reference should build");

    let topic_watcher = Uuid::new_v4();
    let suppressed_watcher = Uuid::from_u128(0x00000000000040008000000000000001);
    let topic_watcher_security = SecurityContext::new(UserRole::Customer, Some(topic_watcher));
    let suppressed_security = SecurityContext::new(UserRole::Customer, Some(suppressed_watcher));
    subscriptions
        .set_category_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            category.id,
            suppressed_security.clone(),
            topic_subscription_context(tenant_id, &suppressed_security),
        )
        .await
        .expect("category subscription should be stored");
    subscriptions
        .set_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            topic_watcher_security.clone(),
            topic_subscription_context(tenant_id, &topic_watcher_security),
        )
        .await
        .expect("topic-level watching subscription should be stored");
    subscriptions
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            suppressed_security.clone(),
            topic_subscription_context(tenant_id, &suppressed_security),
            UpdateForumSubscriptionInput {
                level: ForumSubscriptionLevel::Normal,
                notify_replies: Some(false),
                ..UpdateForumSubscriptionInput::watching()
            },
        )
        .await
        .expect("explicit topic-level preference should be stored");

    let reply_descriptor = provider
        .describe_event(DescribeNotificationRequest {
            event: reply_source_event.clone(),
        })
        .await
        .expect("reply event should be described")
        .expect("approved reply on an open topic should be notifiable");
    assert_eq!(
        withdrawn
            .describe_event(DescribeNotificationRequest {
                event: reply_source_event.clone()
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .resolve_audience(ResolveNotificationAudienceRequest {
                event: reply_source_event.clone(),
                descriptor: reply_descriptor.clone(),
                cursor: None,
                limit: 1,
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .authorize_target_open(AuthorizeNotificationTargetRequest {
                tenant_id,
                recipient_id: first_recipient,
                target: reply_descriptor.target.clone(),
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        reply_descriptor.notification_type.as_str(),
        "forum.topic.replied"
    );
    assert_eq!(
        reply_descriptor.template_key.as_str(),
        "forum.topic.replied"
    );
    assert_eq!(reply_descriptor.target.id, reply.id);
    assert_eq!(
        reply_descriptor.target.kind,
        NotificationTargetKind::new("forum.reply").expect("reply target kind")
    );
    let reply_id = reply.id.to_string();
    assert_eq!(
        reply_descriptor.template_data.get("reply_id"),
        Some(reply_id.as_str())
    );
    assert_eq!(
        reply_descriptor.template_data.get("topic_id"),
        Some(topic_id.as_str())
    );

    let reply_audience = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: reply_source_event.clone(),
            descriptor: reply_descriptor.clone(),
            cursor: None,
            limit: 10,
        })
        .await
        .expect("first reply audience page should resolve");
    assert_eq!(
        reply_audience
            .recipients()
            .iter()
            .map(|candidate| candidate.recipient_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([author_id, topic_watcher]),
        "the auto-subscribed topic author and explicit topic watcher resolve before the owning category"
    );

    let mut reply_recipients: BTreeSet<_> = reply_audience
        .recipients()
        .iter()
        .map(|candidate| candidate.recipient_id)
        .collect();
    let mut cursor = reply_audience
        .next_cursor()
        .cloned()
        .expect("the topic stage should hand off to the category stage");
    let mut complete = false;
    for page_index in 0..8 {
        let page = provider
            .resolve_audience(ResolveNotificationAudienceRequest {
                event: reply_source_event.clone(),
                descriptor: reply_descriptor.clone(),
                cursor: Some(cursor.clone()),
                limit: 1,
            })
            .await
            .expect("reply audience page should resolve");
        if page_index == 0 {
            assert!(
                page.recipients().is_empty(),
                "the first category row is suppressed"
            );
            assert!(
                page.next_cursor().is_some(),
                "suppressed rows must not end the scan"
            );
        }
        reply_recipients.extend(
            page.recipients()
                .iter()
                .map(|candidate| candidate.recipient_id),
        );
        match page.next_cursor() {
            Some(next) => cursor = next.clone(),
            None => {
                complete = page.is_complete();
                break;
            }
        }
    }
    assert!(
        complete,
        "the reply audience walk must terminate with a complete page"
    );
    assert_eq!(
        reply_recipients,
        BTreeSet::from([first_recipient, author_id, topic_watcher])
    );
    assert!(
        !reply_recipients.contains(&suppressed_watcher),
        "an explicit topic-level opt-out must win over the category default"
    );
    assert!(
        !reply_recipients.contains(&second_recipient),
        "the reply author must not be notified about their own reply"
    );

    let reply_authorization = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id,
            recipient_id: topic_watcher,
            target: reply_descriptor.target.clone(),
        })
        .await
        .expect("reply target authorization should complete");
    match reply_authorization {
        NotificationOpenAuthorization::Allowed { route } => assert_eq!(
            route.as_str(),
            format!(
                "/modules/forum?category={}&topic={}&reply={}",
                category.id, topic.id, reply.id
            )
        ),
        NotificationOpenAuthorization::Unavailable => {
            panic!("approved reply on an open topic should be openable")
        }
    }

    let malformed = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: reply_source_event.clone(),
            descriptor: reply_descriptor.clone(),
            cursor: Some(
                NotificationAudienceCursor::new("z:00000000-0000-0000-0000-000000000000")
                    .expect("cursor wrapper should accept the test value"),
            ),
            limit: 10,
        })
        .await;
    assert!(
        matches!(malformed, Err(NotificationProviderError::InvalidEvent)),
        "an unknown reply audience stage must fail closed instead of restarting the walk"
    );

    let deleted_topic = TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Deleted topic proof".into(),
                slug: Some("deleted-topic-proof".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Deleted topic target"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("topic for soft-delete test should be created");
    let deleted_target = NotificationTargetRef {
        owner: NotificationSourceSlug::new("forum").expect("source slug"),
        kind: NotificationTargetKind::new("forum.topic").expect("topic target kind"),
        id: deleted_topic.id,
    };
    TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .delete(storage, deleted_topic.id, admin.clone())
        .await
        .expect("owner soft-delete should atomically archive the topic");
    let deleted_authorization = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id,
            recipient_id: first_recipient,
            target: deleted_target,
        })
        .await
        .expect("soft-deleted target authorization should complete");
    assert_eq!(
        deleted_authorization,
        NotificationOpenAuthorization::Unavailable
    );

    let restricted_topic = TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Mobile provider proof".into(),
                slug: Some("mobile-provider-proof".into()),
                body: rustok_api::RichTextDocument::single_paragraph(
                    "This topic is visible only in the mobile channel.",
                ),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: Some(vec!["mobile".into()]),
            },
        )
        .await
        .expect("channel-restricted topic should be created");
    let restricted_event = rustok_api::StorageScope::try_from(tenant_id)
        .unwrap()
        .rows::<forum_domain_event::Entity>()
        .filter(forum_domain_event::Column::AggregateType.eq("topic"))
        .filter(forum_domain_event::Column::AggregateId.eq(restricted_topic.id))
        .filter(forum_domain_event::Column::EventType.eq("forum.topic.created"))
        .one(&db)
        .await
        .expect("restricted topic event query should succeed")
        .expect("restricted topic-created event should be journaled");
    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: source_event_ref(tenant_id, &restricted_event),
            })
            .await
            .expect("restricted topic descriptor is identity metadata only")
            .is_some()
    );
    let restricted_open = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id,
            recipient_id: first_recipient,
            target: NotificationTargetRef {
                owner: NotificationSourceSlug::new("forum").expect("source slug"),
                kind: NotificationTargetKind::new("forum.topic").expect("topic target kind"),
                id: restricted_topic.id,
            },
        })
        .await
        .expect("restricted topic authorization should fail closed");
    assert_eq!(restricted_open, NotificationOpenAuthorization::Unavailable);
    let restricted_mention_event = seed_user_mention_event(
        &db,
        tenant_id,
        author_id,
        restricted_topic.id,
        first_recipient,
    )
    .await;
    assert!(
        provider
            .describe_event(DescribeNotificationRequest {
                event: source_event_ref(tenant_id, &restricted_mention_event),
            })
            .await
            .expect("restricted mention description should fail closed")
            .is_none()
    );

    let mention_event =
        seed_user_mention_event(&db, tenant_id, author_id, topic.id, first_recipient).await;
    let mention_source_event = source_event_ref(tenant_id, &mention_event);
    let mention_descriptor = provider
        .describe_event(DescribeNotificationRequest {
            event: mention_source_event.clone(),
        })
        .await
        .expect("user mention event should be described")
        .expect("visible user mention should be notifiable");
    assert_eq!(
        mention_descriptor.notification_type.as_str(),
        "forum.mention.user_added"
    );
    assert_eq!(mention_descriptor.target.id, topic.id);
    assert_eq!(
        mention_descriptor.template_data.get("source_kind"),
        Some("topic")
    );
    assert_eq!(
        withdrawn
            .describe_event(DescribeNotificationRequest {
                event: mention_source_event.clone()
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    assert_eq!(
        withdrawn
            .resolve_audience(ResolveNotificationAudienceRequest {
                event: mention_source_event.clone(),
                descriptor: mention_descriptor.clone(),
                cursor: None,
                limit: 1,
            })
            .await
            .unwrap_err(),
        retryable_withdrawal
    );
    let mention_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: mention_source_event.clone(),
            descriptor: mention_descriptor.clone(),
            cursor: None,
            limit: 1,
        })
        .await
        .expect("user mention audience should resolve");
    assert_eq!(mention_page.recipients().len(), 1);
    assert_eq!(mention_page.recipients()[0].recipient_id, first_recipient);
    assert!(mention_page.is_complete());

    let cross_tenant = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id: Uuid::new_v4(),
            recipient_id: first_recipient,
            target: descriptor.target.clone(),
        })
        .await
        .expect("cross-tenant authorization should fail closed");
    assert_eq!(cross_tenant, NotificationOpenAuthorization::Unavailable);

    ModerationService::new(db.clone(), event_bus)
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .close_topic(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin,
        )
        .await
        .expect("topic should close through owner workflow");
    let closed = provider
        .authorize_target_open(AuthorizeNotificationTargetRequest {
            tenant_id,
            recipient_id: first_recipient,
            target: descriptor.target,
        })
        .await
        .expect("closed target authorization should fail closed");
    assert_eq!(closed, NotificationOpenAuthorization::Unavailable);
    let closed_mention_page = provider
        .resolve_audience(ResolveNotificationAudienceRequest {
            event: mention_source_event,
            descriptor: mention_descriptor,
            cursor: None,
            limit: 1,
        })
        .await
        .expect("closed mention source should fail closed without provider error");
    assert!(closed_mention_page.recipients().is_empty());
    assert!(closed_mention_page.is_complete());

    // A separate empty SQLite database exercises the real query failure
    // without disabling or destroying the owner's journal foreign keys.
    let missing_journal_db = Database::connect("sqlite::memory:")
        .await
        .expect("empty fault fixture database should connect");
    let mut missing_journal_extensions = ModuleRegistry::new()
        .register(NotificationsModule)
        .register(ForumModule)
        .build_runtime_extensions()
        .expect("fault fixture selects the same source factory");
    let missing_journal_host = missing_journal_extensions.apply_to_host_runtime(
        HostRuntimeContext::new(missing_journal_db)
            .with_shared_value(forum_public_settings::default_settings_reader()),
    );
    let missing_journal_sources = materialize_notification_source_registry(
        &mut missing_journal_extensions,
        &missing_journal_host,
    )
    .expect("fault fixture source should materialize");
    let error = missing_journal_sources
        .get_by_str("forum")
        .unwrap()
        .describe_event(DescribeNotificationRequest {
            event: topic_source_event,
        })
        .await
        .expect_err("database failure should be classified");
    assert_eq!(
        error,
        NotificationProviderError::Internal { retryable: true }
    );
}

fn topic_subscription_context(tenant_id: Uuid, security: &SecurityContext) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(security.user_id.unwrap_or_else(Uuid::nil).to_string()),
        "en",
        "forum-notification-source-subscription-write",
    )
}

fn source_event_ref(
    tenant_id: Uuid,
    event: &forum_domain_event::Model,
) -> NotificationSourceEventRef {
    NotificationSourceEventRef::new(
        tenant_id,
        event.event_id,
        NotificationSourceSlug::new("forum").expect("source slug"),
        NotificationTypeKey::new(event.event_type.clone()).expect("event type"),
        u64::try_from(event.sequence_no).expect("event sequence should be positive"),
    )
    .expect("source event reference")
}

async fn seed_user_mention_event(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    topic_id: Uuid,
    mentioned_user_id: Uuid,
) -> forum_domain_event::Model {
    let revision = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq("topic"))
        .filter(forum_relation_revision::Column::TargetId.eq(topic_id))
        .filter(forum_relation_revision::Column::Locale.eq("en"))
        .order_by_desc(forum_relation_revision::Column::RevisionId)
        .one(db)
        .await
        .expect("relation revision query should succeed")
        .expect("topic relation revision should exist");

    forum_user_mention::ActiveModel {
        tenant_id: Set(tenant_id),
        source_kind: Set("topic".to_string()),
        source_id: Set(topic_id),
        source_locale: Set("en".to_string()),
        source_revision_id: Set(revision.revision_id),
        mentioned_user_id: Set(mentioned_user_id),
        handle_snapshot: Set("member-one".to_string()),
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
                aggregate_type: Set("topic".to_string()),
                aggregate_id: Set(topic_id),
                event_type: Set("forum.mention.user_added".to_string()),
                schema_version: Set(1),
                actor_id: Set(Some(actor_id)),
                payload: Set(serde_json::json!({
                    "source_kind": "topic",
                    "source_id": topic_id,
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

async fn setup() -> (DatabaseConnection, TransactionalEventBus) {
    let url = format!(
        "sqlite:file:forum_notification_source_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("notification source sqlite database should connect");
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
