mod support;

use support::TestResult;
use support::category_policy::{exercise_category_topic_policy, seed_category};
use support::postgres::PostgresForumTestDb;

#[tokio::test]
async fn postgres_category_topic_policy_blocks_and_restores_topic_writes() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("category_policy").await? else {
        return Ok(());
    };

    let outcome = exercise_category_topic_policy(&context.db).await;
    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn postgres_standalone_topic_policy_waits_for_category_tree_writer() -> TestResult<()> {
    use rustok_core::{SecurityContext, UserRole};
    use rustok_forum::{CategoryService, UpdateCategoryTopicPolicyInput};
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
    use std::time::Duration;
    use tokio::time::timeout;
    use uuid::Uuid;

    let Some(context) = PostgresForumTestDb::setup("cat_policy_lock").await? else {
        return Ok(());
    };
    let outcome: TestResult<()> = async {
        let tenant = Uuid::new_v4();
        let category = seed_category(&context.db, tenant).await?;
        let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let peer = context.peer().await?;
        let holder = context.db.begin().await?;
        holder
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                [tenant.to_string().into()],
            ))
            .await?;

        let storage = rustok_api::StorageScope::try_from(tenant)?;
        let mut writer = tokio::spawn(async move {
            CategoryService::new(peer)
                .set_topic_policy(
                    storage,
                    category,
                    admin,
                    UpdateCategoryTopicPolicyInput {
                        allows_topics: false,
                    },
                )
                .await
        });
        let waited = timeout(Duration::from_millis(120), &mut writer).await;
        holder.commit().await?;
        assert!(
            waited.is_err(),
            "standalone policy writer bypassed the category-tree fence"
        );
        let result = timeout(Duration::from_secs(5), writer).await???;
        assert!(!result.allows_topics);
        Ok(())
    }
    .await;
    context.cleanup().await?;
    outcome
}
