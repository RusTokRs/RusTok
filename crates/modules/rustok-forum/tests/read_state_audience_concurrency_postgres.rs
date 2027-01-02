mod support;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateTopicInput, ForumAudienceConstraints,
    ForumAudienceFacts, ForumAudienceFactsPort, ForumAudienceFactsRequest,
    ForumCategoryAudiencePolicyService, ForumError, ForumVisibilityScopedReadStateService,
    MarkForumTopicReadInput, MarkForumTopicsReadBatchInput, SetForumCategoryAudiencePolicyInput,
    TopicService,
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
        "forum-read-state-audience-race",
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

async fn row_count(db: &DatabaseConnection, tenant: Uuid, topic: Uuid) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS value FROM forum_topic_read_states
             WHERE tenant_id = $1 AND topic_id = $2",
            [tenant.into(), topic.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("missing read-state count row"))?;
    Ok(row.try_get("", "value")?)
}

#[tokio::test]
async fn audience_revocation_serializes_with_single_and_bulk_read_state_writes() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("read_state_audience_race").await? else {
        return Ok(());
    };
    let outcome = exercise_read_state_audience_race(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise_read_state_audience_race(database: &PostgresForumTestDb) -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let user_id = Uuid::new_v4();
    let viewer = SecurityContext::new(UserRole::Customer, Some(user_id));
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(database.db.clone())));
    let category = CategoryService::new(database.db.clone())
        .with_event_bus(bus.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Read-state audience lock".into(),
                slug: "read-state-audience-lock".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await?;
    let topics = {
        let service = TopicService::new(database.db.clone(), bus.clone());
        let mut ids = Vec::new();
        for index in 0..3 {
            let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
            let topic = service
                .create(
                    rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                    author,
                    CreateTopicInput {
                        locale: "en".into(),
                        category_id: category.id,
                        title: format!("Read-state race {index}"),
                        slug: Some(format!("read-state-race-{index}")),
                        body: rustok_api::RichTextDocument::single_paragraph("Body"),
                        metadata: serde_json::json!({}),
                        tags: Vec::new(),
                        channel_slugs: None,
                    },
                )
                .await?;
            ids.push(topic.id);
        }
        ids
    };
    let policy_service =
        ForumCategoryAudiencePolicyService::new(database.db.clone()).with_event_bus(bus.clone());
    let policy = |minimum_trust_level| SetForumCategoryAudiencePolicyInput {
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
            policy(5),
        )
        .await?;

    // The owner-visible single-topic path must wait for a revocation and then
    // deny the write using the policy committed before its own transaction.
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let service =
        ForumVisibilityScopedReadStateService::with_audience_facts(peer, Arc::new(FixedTrustFacts));
    let topic_id = topics[0];
    let viewer_for_task = viewer.clone();
    let mut task = tokio::spawn(async move {
        service
            .mark_topic_read_with_audience_context(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id,
                viewer_for_task,
                viewer_context(tenant, user_id),
                MarkForumTopicReadInput {
                    last_read_position: 0,
                    last_read_revision: 0,
                },
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut task)
            .await
            .is_err(),
        "single read-state write must wait for the category audience lock"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let result = timeout(Duration::from_secs(5), task).await??;
    assert!(
        matches!(&result, Err(ForumError::TopicNotFound(id)) if *id == topic_id),
        "single read-state write must use the committed audience policy: {result:?}"
    );
    assert_eq!(row_count(&database.db, tenant, topic_id).await?, 0);

    // The storefront current-position path also checks route visibility and
    // the richer audience policy inside the write transaction.
    policy_service
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category.id,
            admin.clone(),
            policy(5),
        )
        .await?;
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let service =
        ForumVisibilityScopedReadStateService::with_audience_facts(peer, Arc::new(FixedTrustFacts));
    let topic_id = topics[1];
    let viewer_for_task = viewer.clone();
    let mut task = tokio::spawn(async move {
        service
            .mark_topic_read_current_with_audience_context(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id,
                viewer_for_task,
                viewer_context(tenant, user_id),
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut task)
            .await
            .is_err(),
        "storefront read-state write must wait for the category audience lock"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let result = timeout(Duration::from_secs(5), task).await??;
    assert!(
        matches!(&result, Err(ForumError::TopicNotFound(id)) if *id == topic_id),
        "storefront read-state write must use the committed audience policy: {result:?}"
    );
    assert_eq!(row_count(&database.db, tenant, topic_id).await?, 0);

    // Tenant-wide bulk marking must not trust a visibility result obtained
    // before the category-tree lock and its transaction were acquired.
    policy_service
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category.id,
            admin.clone(),
            policy(5),
        )
        .await?;
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let service =
        ForumVisibilityScopedReadStateService::with_audience_facts(peer, Arc::new(FixedTrustFacts));
    let viewer_for_task = viewer.clone();
    let mut task = tokio::spawn(async move {
        service
            .mark_all_read_with_audience_context(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                viewer_for_task,
                viewer_context(tenant, user_id),
                MarkForumTopicsReadBatchInput {
                    cursor: None,
                    limit: Some(100),
                },
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut task)
            .await
            .is_err(),
        "bulk read-state write must wait for the category audience lock"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let result = timeout(Duration::from_secs(5), task).await??;
    assert!(
        matches!(&result, Ok(page) if page.processed == 0),
        "bulk read-state write must skip topics denied by the committed policy: {result:?}"
    );
    for topic_id in &topics {
        assert_eq!(row_count(&database.db, tenant, *topic_id).await?, 0);
    }

    // Category-wide marking must recheck the category itself under the same
    // lock, rather than returning a page from a stale category authorization.
    policy_service
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category.id,
            admin,
            policy(5),
        )
        .await?;
    let holder = database.db.begin().await?;
    lock_policy_scope(&holder, tenant).await?;
    let peer = database.peer().await?;
    let service =
        ForumVisibilityScopedReadStateService::with_audience_facts(peer, Arc::new(FixedTrustFacts));
    let viewer_for_task = viewer;
    let category_id = category.id;
    let mut task = tokio::spawn(async move {
        service
            .mark_category_read_with_audience_context(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                category_id,
                viewer_for_task,
                viewer_context(tenant, user_id),
                MarkForumTopicsReadBatchInput {
                    cursor: None,
                    limit: Some(100),
                },
            )
            .await
    });
    assert!(
        timeout(Duration::from_millis(120), &mut task)
            .await
            .is_err(),
        "category read-state write must wait for the category audience lock"
    );
    raise_trust_threshold(&holder, tenant, category.id).await?;
    holder.commit().await?;
    let result = timeout(Duration::from_secs(5), task).await??;
    assert!(
        matches!(&result, Err(ForumError::CategoryNotFound(id)) if *id == category.id),
        "category read-state write must hide the revoked category: {result:?}"
    );
    Ok(())
}
