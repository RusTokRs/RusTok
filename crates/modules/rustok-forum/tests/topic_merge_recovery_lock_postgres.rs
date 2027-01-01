mod support;

use std::{sync::Arc, time::Duration};

use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    ForumError, ForumTopicMergeAudienceReconciliationService,
    ForumTopicMergeReadStateReconciliationService,
    ForumTopicMergeSubscriptionReconciliationService, ForumTopicMergeTagReconciliationService,
    ForumTopicMergeVoteReconciliationService, ReconcileForumTopicMergeAudienceInput,
    ReconcileForumTopicMergeReadStatesInput, ReconcileForumTopicMergeSubscriptionsInput,
    ReconcileForumTopicMergeTagsInput, ReconcileForumTopicMergeVotesInput,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use tokio::time::timeout;
use uuid::Uuid;

use support::{TestResult, postgres::PostgresForumTestDb, test_error};

#[tokio::test]
async fn standalone_merge_recovery_waits_for_merge_lock_before_receipt_lookup() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("merge_recovery_lock").await? else {
        return Ok(());
    };
    let outcome = exercise_recovery_lock(&database).await;
    database.cleanup().await?;
    outcome
}

async fn exercise_recovery_lock(database: &PostgresForumTestDb) -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    for kind in 0..5 {
        let peer = database.peer().await?;
        let holder = database.db.begin().await?;
        holder
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 21))",
                [format!("forum-topic-merge:{tenant}").into()],
            ))
            .await?;

        let actor = actor.clone();
        let recovery = async move {
            let merge = Uuid::new_v4();
            let operation_id = Uuid::new_v4();
            let reason = "Recovery lock regression".to_owned();
            let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(peer.clone())));
            match kind {
                0 => ForumTopicMergeSubscriptionReconciliationService::new(peer)
                    .reconcile_merge_subscriptions(
                        rustok_api::StorageScope::try_from(tenant).unwrap(),
                        merge,
                        actor,
                        ReconcileForumTopicMergeSubscriptionsInput {
                            operation_id,
                            reason,
                        },
                    )
                    .await
                    .map(|_| ()),
                1 => ForumTopicMergeReadStateReconciliationService::new(peer)
                    .reconcile_merge_read_states(
                        rustok_api::StorageScope::try_from(tenant).unwrap(),
                        merge,
                        actor,
                        ReconcileForumTopicMergeReadStatesInput {
                            operation_id,
                            reason,
                        },
                    )
                    .await
                    .map(|_| ()),
                2 => ForumTopicMergeVoteReconciliationService::new(peer)
                    .reconcile_merge_votes(
                        rustok_api::StorageScope::try_from(tenant).unwrap(),
                        merge,
                        actor,
                        ReconcileForumTopicMergeVotesInput {
                            operation_id,
                            reason,
                        },
                    )
                    .await
                    .map(|_| ()),
                3 => ForumTopicMergeTagReconciliationService::new(peer, bus)
                    .reconcile_merge_tags(
                        rustok_api::StorageScope::try_from(tenant).unwrap(),
                        merge,
                        actor,
                        ReconcileForumTopicMergeTagsInput {
                            operation_id,
                            reason,
                        },
                    )
                    .await
                    .map(|_| ()),
                _ => ForumTopicMergeAudienceReconciliationService::new(peer, bus)
                    .reconcile_merge_audience(
                        rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                        merge,
                        actor,
                        ReconcileForumTopicMergeAudienceInput {
                            operation_id,
                            reason,
                        },
                    )
                    .await
                    .map(|_| ()),
            }
        };
        tokio::pin!(recovery);
        let waited = timeout(Duration::from_millis(200), &mut recovery)
            .await
            .is_err();
        holder.rollback().await?;
        if !waited {
            return Err(test_error(format!(
                "recovery kind {kind} bypassed the merge lock"
            )));
        }
        let result = timeout(Duration::from_secs(5), &mut recovery).await?;
        if !matches!(&result, Err(ForumError::Validation(message)) if message.contains("existing merge receipt"))
        {
            return Err(test_error(format!(
                "recovery kind {kind} did not reach the expected missing-receipt validation: {result:?}"
            )));
        }
    }
    Ok(())
}
