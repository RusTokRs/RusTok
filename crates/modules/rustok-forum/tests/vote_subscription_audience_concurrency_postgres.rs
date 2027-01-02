mod support;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumAudienceConstraints, ForumAudienceFacts, ForumAudienceFactsPort,
    ForumAudienceFactsRequest, ForumCategoryAudiencePolicyService, ForumError,
    ForumSubscriptionLevel, ReplyService, SetForumCategoryAudiencePolicyInput, SubscriptionService,
    TopicService, UpdateForumSubscriptionPolicyInput, VoteService,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use tokio::time::timeout;
use uuid::Uuid;

use support::TestResult;
use support::postgres::PostgresForumTestDb;

struct FixedTrustFacts;

#[async_trait]
impl ForumAudienceFactsPort for FixedTrustFacts {
    async fn resolve_forum_audience_facts(
        &self,
        _context: PortContext,
        request: ForumAudienceFactsRequest,
    ) -> Result<ForumAudienceFacts, PortError> {
        Ok(ForumAudienceFacts {
            tenant_id: request.tenant_id,
            user_id: request.user_id,
            trust_level: request.include_trust_level.then_some(8),
            ..ForumAudienceFacts::default()
        })
    }
}

fn viewer_context(tenant: Uuid, user: Uuid) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::user(user.to_string()),
        "en",
        "forum-transaction-audience-race",
    )
}

async fn lock_policy_scope(txn: &DatabaseTransaction, tenant: Uuid) -> TestResult<()> {
    txn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        [tenant.to_string().into()],
    ))
    .await?;
    Ok(())
}

async fn raise_trust_threshold(
    txn: &DatabaseTransaction,
    tenant: Uuid,
    category: Uuid,
) -> TestResult<()> {
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE forum_category_audience_policies
             SET minimum_trust_level = 9, updated_at = NOW()
             WHERE tenant_id = $1 AND category_id = $2",
            [tenant.into(), category.into()],
        ))
        .await?;
    assert_eq!(result.rows_affected(), 1, "test policy must exist");
    Ok(())
}

async fn row_count(
    db: &DatabaseConnection,
    tenant: Uuid,
    subject: Uuid,
    sql: &'static str,
) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            [tenant.into(), subject.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("missing count row"))?;
    Ok(row.try_get("", "value")?)
}

#[tokio::test]
async fn policy_revocation_serializes_with_vote_and_subscription_writes() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("write_audience_race").await? else {
        return Ok(());
    };
    let outcome = exercise(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise(database: &PostgresForumTestDb) -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let user_id = Uuid::new_v4();
    let viewer = SecurityContext::new(UserRole::Customer, Some(user_id));
    let category = CategoryService::new(database.db.clone())
        .with_event_bus(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            database.db.clone(),
        ))))
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Audience lock".into(),
                slug: "audience-lock".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.db.clone())));
    let topic = TopicService::new(database.db.clone(), event_bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Forum audience lock".into(),
                slug: Some("forum-audience-lock".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await?;

    let policy_service = ForumCategoryAudiencePolicyService::new(database.db.clone())
        .with_event_bus(event_bus.clone());
    let input = |minimum_trust_level| SetForumCategoryAudiencePolicyInput {
        constraints: ForumAudienceConstraints {
            minimum_trust_level: Some(minimum_trust_level),
            ..Default::default()
        },
    };
    policy_service
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category.id,
            admin.clone(),
            input(5),
        )
        .await?;

    // Hold the policy writer scope before starting the vote. The vote's
    // transaction must wait; then it must see the newly committed rule.
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let vote_db = database.peer().await?;
    let vote_viewer = viewer.clone();
    let mut vote = tokio::spawn(async move {
        VoteService::new(vote_db.clone())
            .with_event_bus(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
                vote_db,
            ))))
            .with_audience_facts(Arc::new(FixedTrustFacts))
            .set_topic_vote(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic.id,
                vote_viewer,
                viewer_context(tenant, user_id),
                1,
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut vote)
            .await
            .is_err(),
        "vote must wait while the policy writer owns the advisory lock"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let vote_result = timeout(Duration::from_secs(5), vote).await??;
    assert!(
        matches!(&vote_result, Err(ForumError::TopicNotFound(id)) if *id == topic.id),
        "the vote must be denied against the newly committed policy: {vote_result:?}"
    );
    assert_eq!(
        row_count(
            &database.db,
            tenant,
            topic.id,
            "SELECT COUNT(*)::BIGINT AS value FROM forum_topic_votes
             WHERE tenant_id = $1 AND topic_id = $2",
        )
        .await?,
        0
    );

    // Repeat with the subscription writer: it must honor the same policy
    // lock and must not persist a watching subscription after revocation.
    policy_service
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category.id,
            admin,
            input(5),
        )
        .await?;
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let subscription_db = database.peer().await?;
    let mut subscription = tokio::spawn(async move {
        SubscriptionService::new(subscription_db)
            .with_audience_facts(Arc::new(FixedTrustFacts))
            .set_topic_subscription(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic.id,
                viewer,
                viewer_context(tenant, user_id),
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut subscription)
            .await
            .is_err(),
        "subscription must wait while the policy owner holds its scope"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let result = timeout(Duration::from_secs(5), subscription).await??;
    assert!(
        matches!(&result, Err(ForumError::TopicNotFound(id)) if *id == topic.id),
        "subscription must use the committed restrictive policy: {result:?}"
    );
    assert_eq!(
        row_count(
            &database.db,
            tenant,
            topic.id,
            "SELECT COUNT(*)::BIGINT AS value FROM forum_topic_subscriptions
             WHERE tenant_id = $1 AND topic_id = $2",
        )
        .await?,
        0
    );
    Ok(())
}

async fn projection_revision(db: &DatabaseConnection, tenant: Uuid) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COALESCE(MAX(revision), 0)::BIGINT AS value
             FROM forum_projection_revision_counters WHERE tenant_id = $1",
            [tenant.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("missing projection revision aggregate"))?;
    Ok(row.try_get("", "value")?)
}

#[tokio::test]
async fn identical_votes_do_not_advance_search_projection_revision() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("vote_noop").await? else {
        return Ok(());
    };
    let outcome = exercise_vote_noop(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise_vote_noop(database: &PostgresForumTestDb) -> TestResult<()> {
    let db = &database.db;
    let tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let user_id = Uuid::new_v4();
    let voter = SecurityContext::new(UserRole::Customer, Some(user_id));
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let category = CategoryService::new(db.clone())
        .with_event_bus(bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Vote no-op".into(),
                slug: "vote-noop".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await?;
    let topic = TopicService::new(db.clone(), bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Vote no-op topic".into(),
                slug: Some("vote-noop-topic".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await?;
    let reply = ReplyService::new(db.clone(), bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin,
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Reply"),
                parent_reply_id: None,
            },
        )
        .await?;
    let votes = VoteService::new(db.clone()).with_event_bus(bus);
    let mut expected = projection_revision(db, tenant).await?;
    for (value, delta) in [(1, 1), (1, 0), (-1, 1), (-1, 0)] {
        votes
            .set_topic_vote(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic.id,
                voter.clone(),
                viewer_context(tenant, user_id),
                value,
            )
            .await?;
        expected += delta;
        assert_eq!(projection_revision(db, tenant).await?, expected);
        votes
            .set_reply_vote(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                reply.id,
                voter.clone(),
                viewer_context(tenant, user_id),
                value,
            )
            .await?;
        expected += delta;
        assert_eq!(projection_revision(db, tenant).await?, expected);
        let topic_vote = votes
            .topic_vote_summary(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic.id,
                Some(user_id),
            )
            .await?;
        let reply_vote = votes
            .reply_vote_summary(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                reply.id,
                Some(user_id),
            )
            .await?;
        assert_eq!(
            (topic_vote.score, topic_vote.current_user_vote),
            (value, Some(value))
        );
        assert_eq!(
            (reply_vote.score, reply_vote.current_user_vote),
            (value, Some(value))
        );
    }
    // A merge/recovery owns the same topic vote scope while selecting rows.
    // A clear must wait rather than remove a row from its reconciliation snapshot.
    let holder = db.begin().await?;
    holder
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 28))",
            [format!("forum-topic-vote:{tenant}:{}", topic.id).into()],
        ))
        .await?;
    let peer = database.peer().await?;
    let clear_voter = voter.clone();
    let topic_id = topic.id;
    let mut clear = tokio::spawn(async move {
        VoteService::new(peer.clone())
            .with_event_bus(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
                peer,
            ))))
            .clear_topic_vote(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id,
                clear_voter,
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut clear)
            .await
            .is_err()
    );
    holder.commit().await?;
    timeout(Duration::from_secs(5), clear).await???;
    expected += 1;
    assert_eq!(projection_revision(db, tenant).await?, expected);

    // A reply move owns the category-tree scope before changing its parent.
    // The clear must wait before it deletes or selects the projection target.
    let holder = db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let clear_voter = voter.clone();
    let reply_id = reply.id;
    let mut clear = tokio::spawn(async move {
        VoteService::new(peer.clone())
            .with_event_bus(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
                peer,
            ))))
            .clear_reply_vote(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                reply_id,
                clear_voter,
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut clear)
            .await
            .is_err()
    );
    holder.commit().await?;
    timeout(Duration::from_secs(5), clear).await???;
    expected += 1;
    assert_eq!(projection_revision(db, tenant).await?, expected);

    // Repeated and missing-target clears are still blind no-ops.
    votes
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            topic.id,
            voter.clone(),
        )
        .await?;
    votes
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            reply.id,
            voter.clone(),
        )
        .await?;
    votes
        .clear_topic_vote(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            Uuid::new_v4(),
            voter.clone(),
        )
        .await?;
    votes
        .clear_reply_vote(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            Uuid::new_v4(),
            voter,
        )
        .await?;
    assert_eq!(projection_revision(db, tenant).await?, expected);
    Ok(())
}

#[tokio::test]
async fn concurrent_first_subscription_policy_saves_report_revision_conflict() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("subscription_policy_race").await? else {
        return Ok(());
    };
    let outcome = exercise_subscription_policy_race(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise_subscription_policy_race(database: &PostgresForumTestDb) -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let mut writers = Vec::new();
    for enabled in [true, false] {
        let peer = database.peer().await?;
        let security = admin.clone();
        writers.push(tokio::spawn(async move {
            SubscriptionService::new(peer)
                .update_policy(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    security,
                    UpdateForumSubscriptionPolicyInput {
                        auto_subscribe_topic_authors: enabled,
                        topic_author_level: ForumSubscriptionLevel::Watching,
                        auto_subscribe_reply_participants: false,
                        reply_participant_level: ForumSubscriptionLevel::Tracking,
                        expected_revision: Some(0),
                    },
                )
                .await
        }));
    }
    for writer in &mut writers {
        assert!(timeout(Duration::from_millis(120), writer).await.is_err());
    }
    holder.commit().await?;

    let mut successes = 0;
    let mut conflicts = 0;
    for writer in writers {
        match timeout(Duration::from_secs(5), writer).await?? {
            Ok(policy) => {
                assert_eq!(policy.revision, 1);
                successes += 1;
            }
            Err(ForumError::SubscriptionRevisionConflict) => conflicts += 1,
            Err(error) => return Err(error.into()),
        }
    }
    assert_eq!((successes, conflicts), (1, 1));
    let stored = SubscriptionService::new(database.db.clone())
        .get_policy(rustok_api::StorageScope::try_from(tenant).unwrap(), admin)
        .await?;
    assert!(stored.explicit);
    assert_eq!(stored.revision, 1);
    Ok(())
}

#[tokio::test]
async fn blind_topic_subscription_clear_observes_committed_owner_state() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("subscription_clear_race").await? else {
        return Ok(());
    };
    let outcome = exercise_subscription_clear_race(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise_subscription_clear_race(database: &PostgresForumTestDb) -> TestResult<()> {
    let db = &database.db;
    let tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let user_id = Uuid::new_v4();
    let viewer = SecurityContext::new(UserRole::Customer, Some(user_id));
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let category = CategoryService::new(db.clone())
        .with_event_bus(bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Clear race".into(),
                slug: "clear-race".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await?;
    let topic = TopicService::new(db.clone(), bus)
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin,
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Subscription clear race".into(),
                slug: Some("subscription-clear-race".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await?;
    let topic_id = topic.id;
    let subscriptions = SubscriptionService::new(db.clone());
    let initial = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            topic_id,
            viewer.clone(),
            viewer_context(tenant, user_id),
        )
        .await?;
    assert!(!initial.explicit);

    // Model an automatic subscription still inside its owner transaction.
    let holder = db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let security = viewer.clone();
    let mut clear = tokio::spawn(async move {
        SubscriptionService::new(peer)
            .clear_topic_subscription(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id,
                security,
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut clear)
            .await
            .is_err()
    );
    holder
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO forum_topic_subscriptions
                (tenant_id, topic_id, user_id, level, notify_mentions, notify_replies,
                 notify_new_topics, digest_mode, revision, created_at, updated_at)
             VALUES ($1, $2, $3, 'watching', TRUE, TRUE, TRUE, 'immediate', 1, NOW(), NOW())",
            [tenant.into(), topic_id.into(), user_id.into()],
        ))
        .await?;
    holder.commit().await?;
    timeout(Duration::from_secs(5), clear).await???;
    let cleared = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            topic_id,
            viewer.clone(),
            viewer_context(tenant, user_id),
        )
        .await?;
    assert!(cleared.explicit);
    assert_eq!(cleared.level, ForumSubscriptionLevel::Normal);
    assert_eq!(cleared.revision, 2);

    // Model merge reconciliation removing a source subscription while a
    // blind clear waits on the same subscription scope. It must not recreate it.
    let holder = db.begin().await?;
    holder
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 22))",
            [format!("forum-topic-subscription:{tenant}:{topic_id}").into()],
        ))
        .await?;
    let peer = database.peer().await?;
    let security = viewer.clone();
    let mut clear = tokio::spawn(async move {
        SubscriptionService::new(peer)
            .clear_topic_subscription(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id,
                security,
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut clear)
            .await
            .is_err()
    );
    holder
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM forum_topic_subscriptions WHERE tenant_id = $1 AND topic_id = $2 AND user_id = $3",
            [tenant.into(), topic_id.into(), user_id.into()],
        ))
        .await?;
    holder.commit().await?;
    timeout(Duration::from_secs(5), clear).await???;
    let missing = subscriptions
        .get_topic_subscription(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            topic_id,
            viewer.clone(),
            viewer_context(tenant, user_id),
        )
        .await?;
    assert!(!missing.explicit);
    assert_eq!(missing.revision, 0);
    subscriptions
        .clear_topic_subscription(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            Uuid::new_v4(),
            viewer,
        )
        .await?;
    Ok(())
}
