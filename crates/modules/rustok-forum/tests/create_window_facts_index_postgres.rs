mod support;

use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use support::postgres::with_owned_postgres_forum_db;
use support::{TestResult, test_error};

const TOPIC_INDEX: &str = "idx_forum_topics_tenant_author_created_at";
const REPLY_INDEX: &str = "idx_forum_replies_tenant_author_created_at";

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn create_window_queries_use_author_time_indexes_on_postgres() -> TestResult<()> {
    with_owned_postgres_forum_db("create_window_index", |context| async move {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();

        let before = seqscan_setting(&context.db).await?;
        let txn = context.db.begin().await?;
        txn.execute_unprepared("SET LOCAL enable_seqscan = off").await?;
        assert_eq!(seqscan_setting(&txn).await?, "off");
        for (table, index_name) in [
            ("forum_topics", TOPIC_INDEX),
            ("forum_replies", REPLY_INDEX),
        ] {
            let sql = create_window_proof_sql(table, tenant_id, user_id);
            let plan = explain_json(&txn, &sql).await?;
            let root = plan
                .as_array()
                .and_then(|items| items.first())
                .and_then(|item| item.get("Plan"))
                .ok_or_else(|| {
                    test_error(format!(
                        "{table} create-window EXPLAIN JSON is missing the root Plan"
                    ))
                })?;
            let mut nodes = Vec::new();
            collect_plan_nodes(root, &mut nodes);
            let index_names = nodes
                .iter()
                .filter_map(|node| node.get("Index Name").and_then(Value::as_str))
                .collect::<Vec<_>>();
            if !index_names.iter().any(|observed| observed == &index_name) {
                return Err(test_error(format!(
                    "{table} create-window plan must use {index_name}; observed indexes: {index_names:?}"
                )));
            }

            assert_index_definition(
                &txn,
                index_name,
                &["tenant_id", "author_id", "created_at DESC", "author_id IS NOT NULL"],
            )
            .await?;
        }
        // The forced scan preference is transaction-local, never a pool-wide
        // setting that survives this proof.
        txn.rollback().await?;
        assert_eq!(seqscan_setting(&context.db).await?, before);
        Ok(())
    })
    .await
}

/// Proof-only mirror of the owner query in
/// `services/posting_policy_create_window_facts.rs`.
fn create_window_proof_sql(table: &str, tenant_id: Uuid, user_id: Uuid) -> String {
    format!(
        r#"
SELECT COUNT(*)::bigint AS create_count
FROM {table}
WHERE tenant_id = '{tenant_id}'
  AND author_id = '{user_id}'
  AND created_at >= TIMESTAMPTZ '2026-07-28 11:00:00+00'
  AND created_at <= TIMESTAMPTZ '2026-07-28 12:00:00+00'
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
        .ok_or_else(|| test_error("create-window EXPLAIN JSON returned no row"))?;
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
