mod support;

use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use support::postgres::with_owned_postgres_forum_db;
use support::{TestResult, test_error};

const TOPIC_INDEX: &str = "idx_forum_topics_tenant_author_retained";
const REPLY_INDEX: &str = "idx_forum_replies_tenant_author_approved_retained";

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn approved_posts_aggregate_uses_partial_author_indexes_on_postgres() -> TestResult<()> {
    with_owned_postgres_forum_db("approved_posts_index", |context| async move {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        // An empty relation makes competing B-tree costs effectively tied.
        // Seed actual owner tables, including other authors, then collect
        // statistics and visibility information instead of dropping rival indexes.
        seed_author_distribution(&context.db, tenant_id, user_id).await?;
        let sql = approved_posts_proof_sql(tenant_id, user_id);
        let counts = context
            .db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                sql.clone(),
            ))
            .await?
            .ok_or_else(|| test_error("approved-post aggregate returned no row"))?;
        assert_eq!(counts.try_get::<i64>("", "approved_topics")?, 8);
        assert_eq!(counts.try_get::<i64>("", "approved_replies")?, 8);

        let before = seqscan_setting(&context.db).await?;
        let txn = context.db.begin().await?;
        txn.execute_unprepared("SET LOCAL enable_seqscan = off")
            .await?;
        assert_eq!(seqscan_setting(&txn).await?, "off");
        let plan = explain_json(&txn, &sql).await?;

        let root = plan
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("Plan"))
            .ok_or_else(|| test_error("approved-post EXPLAIN JSON is missing the root Plan"))?;
        let mut nodes = Vec::new();
        collect_plan_nodes(root, &mut nodes);
        let index_names = nodes
            .iter()
            .filter_map(|node| node.get("Index Name").and_then(Value::as_str))
            .collect::<Vec<_>>();

        for index_name in [TOPIC_INDEX, REPLY_INDEX] {
            assert!(
                index_names.iter().any(|observed| observed == &index_name),
                "approved-post plan must use {index_name}; observed indexes: {index_names:?}"
            );
        }

        assert_index_definition(
            &txn,
            TOPIC_INDEX,
            &[
                "tenant_id",
                "author_id",
                "author_id IS NOT NULL",
                "deleted_at IS NULL",
            ],
        )
        .await?;
        assert_index_definition(
            &txn,
            REPLY_INDEX,
            &[
                "tenant_id",
                "author_id",
                "topic_id",
                "author_id IS NOT NULL",
                "approved",
                "deleted_at IS NULL",
            ],
        )
        .await?;

        // The forced scan preference is transaction-local, never a pool-wide
        // setting that survives this proof.
        txn.rollback().await?;
        assert_eq!(seqscan_setting(&context.db).await?, before);
        Ok(())
    })
    .await
}

async fn seed_author_distribution(
    db: &sea_orm::DatabaseConnection,
    tenant: Uuid,
    author: Uuid,
) -> TestResult<()> {
    let category = Uuid::new_v4();
    db.execute_unprepared(&format!(r#"
        INSERT INTO tenants (id) VALUES ('{tenant}');
        INSERT INTO users (id, tenant_id) VALUES ('{author}', '{tenant}');
        INSERT INTO users (id, tenant_id)
        SELECT md5('{tenant}:author:' || n::text)::uuid, '{tenant}'::uuid
        FROM generate_series(1, 63) n;
        INSERT INTO forum_categories (id, tenant_id, moderated, topic_count, reply_count)
        VALUES ('{category}', '{tenant}', FALSE, 0, 0);
        INSERT INTO forum_topics
            (id, tenant_id, category_id, author_id, status, metadata, is_pinned, is_locked, reply_count)
        SELECT md5('{tenant}:topic:' || n::text)::uuid, '{tenant}'::uuid,
            '{category}'::uuid,
            CASE WHEN n % 64 = 0 THEN '{author}'::uuid ELSE md5('{tenant}:author:' || (n % 64)::text)::uuid END,
            'open', '{{}}'::jsonb, FALSE, FALSE, 0
        FROM generate_series(1, 512) n;
        INSERT INTO forum_replies (id, tenant_id, topic_id, author_id, status, position)
        SELECT md5('{tenant}:reply:' || n::text)::uuid, '{tenant}'::uuid,
            md5('{tenant}:topic:' || n::text)::uuid,
            CASE WHEN n % 64 = 0 THEN '{author}'::uuid ELSE md5('{tenant}:author:' || (n % 64)::text)::uuid END,
            CASE WHEN n % 2 = 0 THEN 'approved' ELSE 'pending' END, 1
        FROM generate_series(1, 512) n;
    "#)).await?;
    db.execute_unprepared("VACUUM (ANALYZE) forum_topics")
        .await?;
    db.execute_unprepared("VACUUM (ANALYZE) forum_replies")
        .await?;
    Ok(())
}

/// Proof-only mirror of the owner aggregate in
/// `services/posting_policy_approved_facts.rs`.
fn approved_posts_proof_sql(tenant_id: Uuid, user_id: Uuid) -> String {
    format!(
        r#"
SELECT
    (
        SELECT COUNT(*)::bigint
        FROM forum_topics topic
        WHERE topic.tenant_id = '{tenant_id}'
          AND topic.author_id = '{user_id}'
          AND topic.deleted_at IS NULL
    ) AS approved_topics,
    (
        SELECT COUNT(*)::bigint
        FROM forum_replies reply
        JOIN forum_topics topic
          ON topic.tenant_id = reply.tenant_id
         AND topic.id = reply.topic_id
        WHERE reply.tenant_id = '{tenant_id}'
          AND reply.author_id = '{user_id}'
          AND reply.status = 'approved'
          AND reply.deleted_at IS NULL
          AND topic.deleted_at IS NULL
    ) AS approved_replies
"#
    )
}

async fn seqscan_setting(db: &impl ConnectionTrait) -> TestResult<String> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SHOW enable_seqscan".to_owned(),
        ))
        .await?
        .ok_or_else(|| test_error("PostgreSQL scan setting returned no row"))?;
    Ok(row.try_get("", "enable_seqscan")?)
}

async fn explain_json(db: &impl ConnectionTrait, sql: &str) -> TestResult<Value> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("EXPLAIN (COSTS OFF, FORMAT JSON) {sql}"),
        ))
        .await?
        .ok_or_else(|| test_error("approved-post EXPLAIN JSON returned no row"))?;
    Ok(row.try_get("", "QUERY PLAN")?)
}

async fn assert_index_definition(
    db: &impl ConnectionTrait,
    index_name: &str,
    required_fragments: &[&str],
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT indexdef FROM pg_indexes WHERE schemaname = current_schema() AND indexname = $1",
            vec![index_name.into()],
        ))
        .await?
        .ok_or_else(|| test_error(format!("PostgreSQL migration should create {index_name}")))?;
    let definition = row.try_get::<String>("", "indexdef")?;
    for fragment in required_fragments {
        if !definition.contains(fragment) {
            return Err(test_error(format!(
                "{index_name} is missing `{fragment}`: {definition}"
            )));
        }
    }
    Ok(())
}

fn collect_plan_nodes<'a>(node: &'a Value, nodes: &mut Vec<&'a Value>) {
    nodes.push(node);
    if let Some(children) = node.get("Plans").and_then(Value::as_array) {
        for child in children {
            collect_plan_nodes(child, nodes);
        }
    }
}
