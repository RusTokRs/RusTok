#[path = "support/stored_settings.rs"]
mod stored_settings;

use std::sync::Arc;
use stored_settings::test_settings_providers;

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumAudienceConstraints, ForumAudienceFacts, ForumAudienceFactsPort,
    ForumAudienceFactsRequest, ForumCategoryAudiencePolicyService, ForumError, ListRepliesFilter,
    ListTopicsFilter, ReplyService, SetForumCategoryAudiencePolicyInput, SubscriptionService,
    TopicService, UpdateForumSubscriptionInput, VoteService,
};
use rustok_outbox::TransactionalEventBus;
use sea_orm::{ActiveValue::Set, Database, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

/// Keeps the stored or default settings and disables the posting cooldowns, so tests that create
/// several posts by one author are not rejected. The cooldown has its own test file.
fn without_posting_cooldown(mut settings: serde_json::Value) -> serde_json::Value {
    if !settings.is_object() {
        settings = serde_json::json!({});
    }
    if let Some(object) = settings.as_object_mut() {
        object.insert(
            "rate_limit_new_topic_seconds".to_string(),
            serde_json::json!(0),
        );
        object.insert(
            "rate_limit_new_reply_seconds".to_string(),
            serde_json::json!(0),
        );
    }
    settings
}

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    stored_settings::setup(without_posting_cooldown(
        serde_json::json!({"use_reactions": false}),
    ))
    .await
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
async fn topic_and_reply_votes_round_trip_through_read_paths() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let reply_service = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let voter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let other_viewer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let category = create_category(&category_service, tenant_id, admin, false).await;
    let topic = topic_service
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Vote me".to_string(),
                slug: Some("vote-me".to_string()),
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
            author,
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect("topic upvote should succeed");
    vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect("reply downvote should succeed");

    let topic_after_vote = topic_service
        .get(storage, voter.clone(), topic.id, "en")
        .await
        .expect("topic should load for voter");
    assert_eq!(topic_after_vote.vote_score, 1);
    assert_eq!(topic_after_vote.current_user_vote, Some(1));

    let reply_after_vote = reply_service
        .get(storage, voter.clone(), reply.id, "en")
        .await
        .expect("reply should load for voter");
    assert_eq!(reply_after_vote.vote_score, -1);
    assert_eq!(reply_after_vote.current_user_vote, Some(-1));

    let page = topic_service
        .list(
            storage,
            voter.clone(),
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
    assert_eq!(topics[0].vote_score, 1);
    assert_eq!(topics[0].current_user_vote, Some(1));

    let replies_page = reply_service
        .list_response_for_topic_with_locale_fallback(
            storage,
            voter.clone(),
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
    assert_eq!(replies_page.items[0].vote_score, -1);
    assert_eq!(replies_page.items[0].current_user_vote, Some(-1));

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect("topic vote should be replaceable");
    let topic_after_flip = topic_service
        .get(storage, voter.clone(), topic.id, "en")
        .await
        .expect("topic should load after vote flip");
    assert_eq!(topic_after_flip.vote_score, -1);
    assert_eq!(topic_after_flip.current_user_vote, Some(-1));

    let topic_for_other_user = topic_service
        .get(storage, other_viewer, topic.id, "en")
        .await
        .expect("topic should load for another viewer");
    assert_eq!(topic_for_other_user.vote_score, -1);
    assert_eq!(topic_for_other_user.current_user_vote, None);

    vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await
        .expect("topic vote should clear");
    vote_service
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
        )
        .await
        .expect("reply vote should clear");
    vote_service
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
        )
        .await
        .expect("repeated reply clear must be idempotent");
    vote_service
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Uuid::new_v4(),
            voter.clone(),
        )
        .await
        .expect("missing reply clear must not disclose reply existence");
    vote_service
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            reply.id,
            voter.clone(),
        )
        .await
        .expect("foreign-tenant reply clear must not reach this tenant's vote");

    let topic_after_clear = topic_service
        .get(storage, voter.clone(), topic.id, "en")
        .await
        .expect("topic should load after clear");
    assert_eq!(topic_after_clear.vote_score, 0);
    assert_eq!(topic_after_clear.current_user_vote, None);

    let reply_after_clear = reply_service
        .get(storage, voter.clone(), reply.id, "en")
        .await
        .expect("reply should load after clear");
    assert_eq!(reply_after_clear.vote_score, 0);
    assert_eq!(reply_after_clear.current_user_vote, None);

    vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Uuid::new_v4(),
            voter.clone(),
        )
        .await
        .expect("missing topic clear must not disclose topic existence");
    vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await
        .expect("repeated topic clear must be idempotent");

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect("topic can be voted again before archival");
    let subscription_service = SubscriptionService::new(db.clone());
    subscription_service
        .set_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
        )
        .await
        .expect("viewer can subscribe before archival");
    let moderation = rustok_forum::ModerationService::new(db.clone(), event_bus);
    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4())),
        )
        .await
        .expect("topic should archive");
    vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await
        .expect("archived topic must still allow removing the caller's vote");
    subscription_service
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await
        .expect("archived topic must still allow clearing its subscription");
    let archived_topic_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await;
    assert!(
        matches!(archived_topic_vote, Err(ForumError::TopicNotFound(id)) if id == topic.id),
        "archived topic must reject new topic votes"
    );
    let archived_reply_vote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await;
    assert!(
        matches!(archived_reply_vote, Err(ForumError::ReplyNotFound(id)) if id == reply.id),
        "archived topic must reject new reply votes as well as topic votes"
    );
}

#[tokio::test]
async fn internal_votes_switch_by_forum_setting_independently_of_reactions_module() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let reply_service = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let voter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let category = create_category(&category_service, tenant_id, admin, false).await;
    let topic = topic_service
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Switch engagement mode".to_string(),
                slug: Some("switch-engagement-mode".to_string()),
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
            author,
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    // The shared Reactions module may be enabled for other modules; Forum still
    // uses internal voting until its own setting explicitly selects Reactions.
    rustok_test_host::enable_module(&db, tenant_id, "reactions", serde_json::json!({}))
        .await
        .expect("enable Reactions");
    set_forum_module_settings(&db, tenant_id, serde_json::json!({"useReactions": false})).await;

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect("topic vote should be available while Forum uses internal voting");
    vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect("reply vote should be available while Forum uses internal voting");

    set_forum_module_settings(&db, tenant_id, serde_json::json!({"useReactions": true})).await;

    let topic_vote_when_reactions_selected = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect_err("internal topic voting must be disabled by the Forum setting");
    assert!(matches!(
        topic_vote_when_reactions_selected,
        ForumError::InternalVotingDisabled
    ));

    let reply_vote_when_reactions_selected = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect_err("internal reply voting must be disabled by the Forum setting");
    assert!(matches!(
        reply_vote_when_reactions_selected,
        ForumError::InternalVotingDisabled
    ));

    let topic_clear_when_reactions_selected = vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await
        .expect_err("clearing internal topic voting must be disabled by the Forum setting");
    assert!(matches!(
        topic_clear_when_reactions_selected,
        ForumError::InternalVotingDisabled
    ));

    let reply_clear_when_reactions_selected = vote_service
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
        )
        .await
        .expect_err("clearing internal reply voting must be disabled by the Forum setting");
    assert!(matches!(
        reply_clear_when_reactions_selected,
        ForumError::InternalVotingDisabled
    ));

    let topic_summary = vote_service
        .topic_vote_summary(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            None,
        )
        .await
        .expect("topic summary should load");
    assert_eq!(topic_summary.score, 0);
    assert_eq!(topic_summary.current_user_vote, None);

    let reply_summary = vote_service
        .reply_vote_summary(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            None,
        )
        .await
        .expect("reply summary should load");
    assert_eq!(reply_summary.score, 0);
    assert_eq!(reply_summary.current_user_vote, None);

    // The canonical cursor read model must use the same tenant engagement
    // settings as ordinary reply reads, even with existing internal votes.
    let read_model = rustok_forum::ForumReadModelService::new(db.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let page = read_model
        .list_replies(
            tenant_id,
            SecurityContext::system(),
            topic.id,
            rustok_forum::ReplyCursorQuery::default(),
        )
        .await
        .expect("reply read model should load");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, reply.id);
    assert_eq!(page.items[0].vote_score, 0);
    assert_eq!(page.items[0].current_user_vote, None);

    set_forum_module_settings(&db, tenant_id, serde_json::json!({"useReactions": false})).await;

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect("topic internal voting should resume when Forum selects voting");
    vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect("reply internal voting should resume when Forum selects voting");
}

#[tokio::test]
async fn vote_summary_preserves_missing_settings_capability_error() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let providers = rustok_forum::ForumSettingsProviders::from_optional_readers(
        None,
        Some(rustok_test_host::transactional_settings_reader(db.clone())),
    );
    let service = VoteService::new(db).with_settings_providers(providers);
    let tenant = Uuid::new_v4();
    let target = Uuid::new_v4();
    let topic_error = service
        .topic_vote_summary(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            target,
            None,
        )
        .await
        .unwrap_err();
    let reply_error = service
        .reply_vote_summary(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            target,
            None,
        )
        .await
        .unwrap_err();
    for error in [topic_error, reply_error] {
        assert_eq!(error.stable_code(), "FORUM_STATIC_SETTINGS_UNAVAILABLE");
    }
}

#[tokio::test]
async fn vote_validation_rejects_invalid_values_and_pending_replies() {
    let (db, event_bus, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let reply_service = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()));
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let voter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let category = create_category(&category_service, tenant_id, admin, true).await;
    let topic = topic_service
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Pending votes".to_string(),
                slug: Some("pending-votes".to_string()),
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
            author,
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Pending reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");

    let invalid_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            0,
        )
        .await
        .expect_err("invalid vote value should be rejected");
    assert!(matches!(invalid_vote, ForumError::Validation(_)));

    let pending_reply_vote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect_err("pending reply must not be votable");
    assert!(matches!(pending_reply_vote, ForumError::Validation(_)));

    let missing_user = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            SecurityContext::system(),
            write_context(tenant_id, &SecurityContext::system()),
            1,
        )
        .await
        .expect_err("system context without user should not vote");
    assert!(matches!(missing_user, ForumError::Forbidden(_)));
}

/// Builds the exact user port context used by vote and subscription writes in tests.
fn write_context(tenant_id: Uuid, security: &SecurityContext) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(security.user_id.unwrap_or_else(Uuid::nil).to_string()),
        "en",
        "test-audience-write",
    )
    .with_deadline(std::time::Duration::from_secs(5))
}

/// Trust facts for the write-audience tests: one low-trust user, everyone else trusted.
struct WriteTrustFactsPort {
    low_trust_user_id: Uuid,
}

#[async_trait]
impl ForumAudienceFactsPort for WriteTrustFactsPort {
    async fn resolve_forum_audience_facts(
        &self,
        _context: PortContext,
        request: ForumAudienceFactsRequest,
    ) -> Result<ForumAudienceFacts, PortError> {
        Ok(ForumAudienceFacts {
            tenant_id: request.tenant_id,
            user_id: request.user_id,
            trust_level: request.include_trust_level.then_some(
                if request.user_id == self.low_trust_user_id {
                    1
                } else {
                    8
                },
            ),
            channel_memberships: Vec::new(),
            group_memberships: Vec::new(),
        })
    }
}

#[tokio::test]
async fn vote_and_subscription_writes_require_owner_audience_and_reject_self_votes() {
    let (db, event_bus, tenant_id) = setup().await;
    let admin_id = Uuid::new_v4();
    let low_trust_id = Uuid::new_v4();
    let trusted_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let low = SecurityContext::new(UserRole::Customer, Some(low_trust_id));
    let trusted = SecurityContext::new(UserRole::Customer, Some(trusted_id));

    // Content is created before the trust layer is attached, so the restriction is applied
    // to already-persisted topics and replies, which is the case the write gate must cover.
    let category = CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Restricted".to_string(),
                slug: "restricted-area".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("restricted category should be created");
    let topic = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()))
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Restricted topic".to_string(),
                slug: Some("restricted-topic".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("restricted topic should be created");
    let reply = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()))
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("restricted reply should be created");
    ForumCategoryAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("restricted category trust layer should persist");

    let vote_service = VoteService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(test_settings_providers(db.clone()))
        .with_audience_facts(Arc::new(WriteTrustFactsPort {
            low_trust_user_id: low_trust_id,
        }));

    // A low-trust user cannot vote on a topic or reply they cannot read; denial is
    // indistinguishable from absence, so the error names the requested id only.
    let low_topic_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            low.clone(),
            write_context(tenant_id, &low),
            1,
        )
        .await;
    assert!(
        matches!(low_topic_vote, Err(ForumError::TopicNotFound(id)) if id == topic.id),
        "restricted topic vote must be denied as not found: {low_topic_vote:?}"
    );
    let low_reply_vote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            low.clone(),
            write_context(tenant_id, &low),
            1,
        )
        .await;
    assert!(
        matches!(low_reply_vote, Err(ForumError::ReplyNotFound(id)) if id == reply.id),
        "restricted reply vote must be denied as not found"
    );

    // A trusted user passes the same gate.
    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
            1,
        )
        .await
        .expect("trusted user should vote on the restricted topic");
    vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
            1,
        )
        .await
        .expect("trusted user should vote on the restricted reply");

    // Authors cannot vote on their own content. The admin created both fixtures.
    let self_topic_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            admin.clone(),
            write_context(tenant_id, &admin),
            1,
        )
        .await;
    assert!(
        matches!(self_topic_vote, Err(ForumError::Forbidden(_))),
        "topic author self-vote must be forbidden"
    );
    let self_reply_vote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            admin.clone(),
            write_context(tenant_id, &admin),
            1,
        )
        .await;
    assert!(
        matches!(self_reply_vote, Err(ForumError::Forbidden(_))),
        "reply author self-vote must be forbidden"
    );

    // Clearing a vote is not audience-gated, so a user who lost access can still remove
    // their own vote.
    vote_service
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            low.clone(),
        )
        .await
        .expect("clearing a vote must not require audience access");

    let missing_topic_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Uuid::new_v4(),
            trusted.clone(),
            write_context(tenant_id, &trusted),
            1,
        )
        .await;
    assert!(matches!(
        missing_topic_vote,
        Err(ForumError::TopicNotFound(_))
    ));

    let subscription_service = SubscriptionService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_audience_facts(Arc::new(WriteTrustFactsPort {
            low_trust_user_id: low_trust_id,
        }));
    let low_subscription = subscription_service
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            low.clone(),
            write_context(tenant_id, &low),
            UpdateForumSubscriptionInput::watching(),
        )
        .await;
    assert!(
        matches!(low_subscription, Err(ForumError::TopicNotFound(id)) if id == topic.id),
        "restricted topic subscription must be denied as not found"
    );
    subscription_service
        .set_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
        )
        .await
        .expect("trusted user should subscribe to the restricted topic");
    subscription_service
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            low.clone(),
        )
        .await
        .expect("clearing a subscription must not require audience access");

    // A committed Forum policy revocation takes effect on all subsequent
    // write attempts, including replacement of existing vote/subscription rows.
    ForumCategoryAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(9),
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("category policy revocation must commit");

    let denied_topic = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
            -1,
        )
        .await;
    assert!(
        matches!(denied_topic, Err(ForumError::TopicNotFound(id)) if id == topic.id),
        "revoked topic writer must not change a vote"
    );
    let denied_reply = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
            -1,
        )
        .await;
    assert!(
        matches!(denied_reply, Err(ForumError::ReplyNotFound(id)) if id == reply.id),
        "revoked reply writer must not change a vote"
    );
    let denied_subscription = subscription_service
        .update_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            trusted.clone(),
            write_context(tenant_id, &trusted),
            UpdateForumSubscriptionInput::watching(),
        )
        .await;
    assert!(
        matches!(denied_subscription, Err(ForumError::TopicNotFound(id)) if id == topic.id),
        "revoked subscriber must not update a subscription"
    );
    subscription_service
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic.id,
            trusted,
        )
        .await
        .expect("revoked subscriber may still clear its own subscription");
}

/// Writes the Forum module settings row that the vote policy reads for this tenant.
async fn set_forum_module_settings(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    settings: serde_json::Value,
) {
    rustok_test_host::replace_module_settings(
        db,
        tenant_id,
        "forum",
        without_posting_cooldown(settings),
    )
    .await
    .expect("replace Forum settings");
}

/// Creates an unmoderated topic and an approved reply, both written by `author`.
async fn create_topic_with_approved_reply(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    admin: SecurityContext,
    author: SecurityContext,
) -> (Uuid, Uuid) {
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category =
        create_category(&CategoryService::new(db.clone()), tenant_id, admin, false).await;
    let topic = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()))
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Policy topic".to_string(),
                slug: Some("policy-topic".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");
    let reply = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(test_settings_providers(db.clone()))
        .create(
            storage,
            author,
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: rustok_api::RichTextDocument::single_paragraph("Approved reply"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("reply should be created");
    (topic.id, reply.id)
}

#[tokio::test]
async fn downvotes_are_rejected_only_while_the_tenant_disables_them() {
    let (db, event_bus, tenant_id) = setup().await;
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let voter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let (topic_id, reply_id) =
        create_topic_with_approved_reply(&db, &event_bus, tenant_id, admin, author).await;

    set_forum_module_settings(
        &db,
        tenant_id,
        serde_json::json!({ "allow_downvotes": false }),
    )
    .await;

    let topic_downvote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect_err("downvotes must be rejected when the tenant disables them");
    assert!(matches!(topic_downvote, ForumError::Validation(_)));

    let reply_downvote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect_err("reply downvotes must be rejected when the tenant disables them");
    assert!(matches!(reply_downvote, ForumError::Validation(_)));

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .expect("upvotes stay available when downvotes are disabled");
    let summary = vote_service
        .topic_vote_summary(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            voter.user_id,
        )
        .await
        .expect("topic vote summary should load");
    assert_eq!(summary.score, 1);

    set_forum_module_settings(
        &db,
        tenant_id,
        serde_json::json!({ "allow_downvotes": true }),
    )
    .await;
    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            -1,
        )
        .await
        .expect("downvotes are accepted again once the tenant enables them");
}

#[tokio::test]
async fn self_votes_are_forbidden_by_default_and_allowed_by_the_tenant_setting() {
    let (db, event_bus, tenant_id) = setup().await;
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let (topic_id, reply_id) =
        create_topic_with_approved_reply(&db, &event_bus, tenant_id, admin, author.clone()).await;

    // No settings row: the default keeps the F2 rule that authors cannot vote on their own content.
    let topic_self_vote = vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            author.clone(),
            write_context(tenant_id, &author),
            1,
        )
        .await
        .expect_err("authors must not vote on their topic by default");
    assert!(matches!(topic_self_vote, ForumError::Forbidden(_)));
    let reply_self_vote = vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply_id,
            author.clone(),
            write_context(tenant_id, &author),
            1,
        )
        .await
        .expect_err("authors must not vote on their reply by default");
    assert!(matches!(reply_self_vote, ForumError::Forbidden(_)));

    set_forum_module_settings(
        &db,
        tenant_id,
        serde_json::json!({ "allow_self_voting": true }),
    )
    .await;

    vote_service
        .set_topic_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            author.clone(),
            write_context(tenant_id, &author),
            1,
        )
        .await
        .expect("authors may vote on their topic when the tenant allows self votes");
    vote_service
        .set_reply_vote(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reply_id,
            author.clone(),
            write_context(tenant_id, &author),
            1,
        )
        .await
        .expect("authors may vote on their reply when the tenant allows self votes");
    let topic_summary = vote_service
        .topic_vote_summary(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            topic_id,
            author.user_id,
        )
        .await
        .expect("topic vote summary should load");
    assert_eq!(topic_summary.score, 1);
}

#[tokio::test]
async fn repeated_identical_votes_preserve_owner_rows() {
    use rustok_forum::entities::{forum_reply_vote, forum_topic_vote};

    let (db, event_bus, tenant_id) = setup().await;
    let vote_service =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let voter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let user_id = voter.user_id.expect("voter is authenticated");
    let (topic_id, reply_id) =
        create_topic_with_approved_reply(&db, &event_bus, tenant_id, admin, author).await;

    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let topic_key = (topic_id, user_id);
    let reply_key = (reply_id, user_id);
    // Seed, retry, and then change each vote. A deliberately old update
    // timestamp makes the no-op assertion independent of clock resolution.
    let old_timestamp = (chrono::Utc::now() - chrono::Duration::days(1)).fixed_offset();
    for value in [1, -1] {
        vote_service
            .set_topic_vote(
                storage,
                topic_id,
                voter.clone(),
                write_context(tenant_id, &voter),
                value,
            )
            .await
            .expect("setting a topic vote should succeed");
        vote_service
            .set_reply_vote(
                storage,
                reply_id,
                voter.clone(),
                write_context(tenant_id, &voter),
                value,
            )
            .await
            .expect("setting a reply vote should succeed");

        let topic = forum_topic_vote::Entity::find_by_id(topic_key)
            .filter(storage.predicate::<forum_topic_vote::Entity>())
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let reply = forum_reply_vote::Entity::find_by_id(reply_key)
            .filter(storage.predicate::<forum_reply_vote::Entity>())
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(topic.value, value);
        assert_eq!(reply.value, value);

        let mut topic_active: forum_topic_vote::ActiveModel = topic.into();
        topic_active.updated_at = Set(old_timestamp);
        let topic_before = forum_topic_vote::Entity::update(topic_active)
            .validate()
            .unwrap()
            .filter(storage.predicate::<forum_topic_vote::Entity>())
            .exec(&db)
            .await
            .unwrap();
        let mut reply_active: forum_reply_vote::ActiveModel = reply.into();
        reply_active.updated_at = Set(old_timestamp);
        let reply_before = forum_reply_vote::Entity::update(reply_active)
            .validate()
            .unwrap()
            .filter(storage.predicate::<forum_reply_vote::Entity>())
            .exec(&db)
            .await
            .unwrap();

        vote_service
            .set_topic_vote(
                storage,
                topic_id,
                voter.clone(),
                write_context(tenant_id, &voter),
                value,
            )
            .await
            .unwrap();
        vote_service
            .set_reply_vote(
                storage,
                reply_id,
                voter.clone(),
                write_context(tenant_id, &voter),
                value,
            )
            .await
            .unwrap();
        assert_eq!(
            forum_topic_vote::Entity::find_by_id(topic_key)
                .filter(storage.predicate::<forum_topic_vote::Entity>())
                .one(&db)
                .await
                .unwrap(),
            Some(topic_before)
        );
        assert_eq!(
            forum_reply_vote::Entity::find_by_id(reply_key)
                .filter(storage.predicate::<forum_reply_vote::Entity>())
                .one(&db)
                .await
                .unwrap(),
            Some(reply_before)
        );
    }
    vote_service
        .clear_topic_vote(storage, topic_id, voter.clone())
        .await
        .unwrap();
    vote_service
        .clear_reply_vote(storage, reply_id, voter.clone())
        .await
        .unwrap();
    assert!(
        forum_topic_vote::Entity::find_by_id(topic_key)
            .filter(storage.predicate::<forum_topic_vote::Entity>())
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        forum_reply_vote::Entity::find_by_id(reply_key)
            .filter(storage.predicate::<forum_reply_vote::Entity>())
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    vote_service
        .set_topic_vote(
            storage,
            topic_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .unwrap();
    vote_service
        .set_reply_vote(
            storage,
            reply_id,
            voter.clone(),
            write_context(tenant_id, &voter),
            1,
        )
        .await
        .unwrap();
    assert_eq!(
        vote_service
            .topic_vote_summary(storage, topic_id, Some(user_id))
            .await
            .unwrap()
            .score,
        1
    );
    assert_eq!(
        vote_service
            .reply_vote_summary(storage, reply_id, Some(user_id))
            .await
            .unwrap()
            .score,
        1
    );
}

#[tokio::test]
async fn vote_summaries_keep_mixed_scores_and_viewer_identity_separate() {
    let (db, event_bus, tenant_id) = setup().await;
    let votes =
        VoteService::new(db.clone()).with_settings_providers(test_settings_providers(db.clone()));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let author = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let upvoter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let downvoter = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let (topic_id, reply_id) =
        create_topic_with_approved_reply(&db, &event_bus, tenant_id, admin, author).await;

    for (voter, value) in [(&upvoter, 1), (&downvoter, -1)] {
        votes
            .set_topic_vote(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                topic_id,
                voter.clone(),
                write_context(tenant_id, voter),
                value,
            )
            .await
            .unwrap();
        votes
            .set_reply_vote(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                reply_id,
                voter.clone(),
                write_context(tenant_id, voter),
                value,
            )
            .await
            .unwrap();
    }
    for (viewer, expected) in [
        (upvoter.user_id, Some(1)),
        (downvoter.user_id, Some(-1)),
        (Some(Uuid::new_v4()), None),
        (None, None),
    ] {
        let topic = votes
            .topic_vote_summary(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                topic_id,
                viewer,
            )
            .await
            .unwrap();
        let reply = votes
            .reply_vote_summary(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                reply_id,
                viewer,
            )
            .await
            .unwrap();
        assert_eq!((topic.score, topic.current_user_vote), (0, expected));
        assert_eq!((reply.score, reply.current_user_vote), (0, expected));
    }
    let foreign_tenant = Uuid::new_v4();
    let topic = votes
        .topic_vote_summary(
            rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
            topic_id,
            upvoter.user_id,
        )
        .await
        .unwrap();
    let reply = votes
        .reply_vote_summary(
            rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
            reply_id,
            downvoter.user_id,
        )
        .await
        .unwrap();
    assert_eq!((topic.score, topic.current_user_vote), (0, None));
    assert_eq!((reply.score, reply.current_user_vote), (0, None));
}
