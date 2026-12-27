#[path = "support/taxonomy_reads.rs"]
mod taxonomy_reads;
use rustok_forum as forum_under_test;
mod support;

use std::{io::Write, sync::Arc, time::Duration};

use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    ForumError, ForumReadModelService, ForumTopicReadStateService, MarkForumTopicReadInput,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use support::postgres::{
    PostgresRejection, execute, expect_postgres_rejected, postgres_backend_pid,
    wait_for_postgres_blocker, with_owned_postgres_forum_db,
};
use support::{TestResult, test_error};
use taxonomy_reads::TestTaxonomy;

const TOPIC_COUNT: usize = 128;
const REPLIES_PER_TOPIC: i64 = 64;
const LAST_READ_REPLY_POSITION: i64 = REPLIES_PER_TOPIC - 1;
const REVISIONS_PER_TOPIC: i64 = 4;
const PROJECTION_TOPIC_COUNT: usize = 100;

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn concurrent_devices_converge_to_component_wise_maximum_on_postgres() -> TestResult<()> {
    with_owned_postgres_forum_db("topic_read_state_concurrency", |context| async move {
        let tenant_id = Uuid::new_v4();
        let concurrent_user_id = Uuid::new_v4();
        execute(&context.db, format!("INSERT INTO tenants (id) VALUES ('{tenant_id}'); INSERT INTO users (id, tenant_id) VALUES ('{concurrent_user_id}', '{tenant_id}');")).await?;
        let topic_id = seed_concurrency_topic(&context.db, tenant_id).await?;
        let latest_revision = latest_topic_revision(&context.db, tenant_id, topic_id).await?;
        // Hold the exact read-state advisory scope while both registered
        // command sessions reach it. The three futures are supervisor-owned.
        let holder_db = context.peer().await?;
        let holder = holder_db.begin().await?;
        holder.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 24))",
            [format!("forum-topic-read-state:{tenant_id}:{topic_id}").into()],
        )).await?;
        let blocker = postgres_backend_pid(&holder).await?;
        let first_db = context.peer().await?;
        let peer = context.peer().await?;
        let first_pid = postgres_backend_pid(&first_db).await?;
        let second_pid = postgres_backend_pid(&peer).await?;
        assert_ne!(first_pid, second_pid);
        assert_ne!(first_pid, blocker);
        assert_ne!(second_pid, blocker);
        let first_security = SecurityContext::new(UserRole::Customer, Some(concurrent_user_id));
        let second_security = first_security.clone();
        let first = ForumTopicReadStateService::new(first_db);
        let second = ForumTopicReadStateService::new(peer.clone());

        let release = async {
            wait_for_postgres_blocker(&context.db, first_pid, blocker).await?;
            wait_for_postgres_blocker(&context.db, second_pid, blocker).await?;
            holder.rollback().await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        let writes = async {
            tokio::try_join!(
                first.mark_topic_read(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    topic_id,
                    first_security,
                    MarkForumTopicReadInput {
                        last_read_position: REPLIES_PER_TOPIC,
                        last_read_revision: 0,
                    },
                ),
                second.mark_topic_read(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    topic_id,
                    second_security,
                    MarkForumTopicReadInput {
                        last_read_position: REPLIES_PER_TOPIC / 2,
                        last_read_revision: latest_revision,
                    },
                )
            )?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::try_join!(release, writes)
        }).await.map_err(|_| test_error("concurrent read-state deadline elapsed"))??;

        let final_state = ForumTopicReadStateService::new(context.db.clone())
            .get_topic_read_state(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                topic_id,
                SecurityContext::new(UserRole::Customer, Some(concurrent_user_id)),
            )
            .await?;
        if final_state.last_read_position != REPLIES_PER_TOPIC
            || final_state.last_read_revision != latest_revision
        {
            return Err(test_error(format!(
                "concurrent read state did not converge: position={}, revision={}, expected_position={REPLIES_PER_TOPIC}, expected_revision={latest_revision}",
                final_state.last_read_position, final_state.last_read_revision
            )));
        }

        assert!(final_state.explicit);
        // Each coordinate has an independent monotonicity guard. A direct
        // syntax error or a different trigger error cannot satisfy this proof.
        for (column, diagnosis) in [
            ("last_read_position", "forum topic read position cannot move backwards"),
            ("last_read_revision", "forum topic read revision cannot move backwards"),
        ] {
            expect_postgres_rejected(
                &peer,
                format!("UPDATE forum_topic_read_states SET {column} = 0 WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}' AND user_id = '{concurrent_user_id}'"),
                PostgresRejection::Trigger(diagnosis),
            ).await?;
            let state = ForumTopicReadStateService::new(context.db.clone())
                .get_topic_read_state(rustok_api::StorageScope::try_from(tenant_id).unwrap(), topic_id, SecurityContext::new(UserRole::Customer, Some(concurrent_user_id))).await?;
            assert_eq!(state, final_state, "rejected direct update changed read state");
        }
        let service = ForumTopicReadStateService::new(context.db.clone());
        let security = SecurityContext::new(UserRole::Customer, Some(concurrent_user_id));
        let stale = service.mark_topic_read(rustok_api::StorageScope::try_from(tenant_id).unwrap(), topic_id, security.clone(), MarkForumTopicReadInput {
            last_read_position: 0,
            last_read_revision: 0,
        }).await?;
        assert_eq!(stale, final_state, "stale device may not move either coordinate backwards");
        for input in [
            MarkForumTopicReadInput { last_read_position: REPLIES_PER_TOPIC + 1, last_read_revision: latest_revision },
            MarkForumTopicReadInput { last_read_position: REPLIES_PER_TOPIC, last_read_revision: latest_revision + 1 },
        ] {
            let result = service.mark_topic_read(rustok_api::StorageScope::try_from(tenant_id).unwrap(), topic_id, security.clone(), input).await;
            assert!(matches!(&result, Err(ForumError::Validation(_))), "future high-water mark must be refused: {result:?}");
        }
        assert_eq!(service.get_topic_read_state(rustok_api::StorageScope::try_from(tenant_id).unwrap(), topic_id, security).await?, final_state);
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn bounded_unread_aggregate_matches_large_fixture_and_plan_contract_on_postgres()
-> TestResult<()> {
    with_owned_postgres_forum_db("topic_unread_aggregate_plan", |context| async move {
        let tenant_id = Uuid::new_v4();
        let reader_id = Uuid::new_v4();
        let (category_id, topic_ids) =
            seed_production_sized_read_fixture(&context.db, tenant_id, reader_id)
                .await
                .map_err(|error| fixture_diagnostic("seed", error))?;
        let mut taxonomy = TestTaxonomy::new();
        taxonomy.tenant = tenant_id;
        taxonomy.category = category_id;
        taxonomy.parent_projection = Some([(category_id, None)].into_iter().collect());
        let taxonomy = Arc::new(taxonomy);
        let projection_ids = topic_ids
            .into_iter()
            .take(PROJECTION_TOPIC_COUNT)
            .collect::<Vec<_>>();
        let security = SecurityContext::new(UserRole::Customer, Some(reader_id));

        let summaries = ForumReadModelService::new(context.db.clone())
            .with_taxonomy_port(taxonomy)
            .summarize_topic_ids(rustok_api::StorageScope::try_from(tenant_id).unwrap(), security, projection_ids.clone())
            .await
            .map_err(|error| fixture_diagnostic("owner summary", error))?;
        if summaries.len() != PROJECTION_TOPIC_COUNT {
            return Err(fixture_diagnostic("owner summary", test_error(format!(
                "bounded unread projection returned {} rows instead of {PROJECTION_TOPIC_COUNT}",
                summaries.len()
            ))));
        }

        for (index, summary) in summaries.iter().enumerate() {
            assert_eq!(
                summary.topic_id, projection_ids[index],
                "summary order or identity changed"
            );
            match index {
                0..=31 => {
                    if !summary.read_state_explicit
                        || summary.unread_count != 1
                        || summary.has_unread_topic_revision
                        || !summary.is_unread
                    {
                        return Err(fixture_diagnostic("owner summary", test_error(format!(
                            "reply-unread fixture mismatch at index {index}: {summary:?}"
                        ))));
                    }
                }
                32..=63 => {
                    if !summary.read_state_explicit
                        || summary.unread_count != 0
                        || !summary.has_unread_topic_revision
                        || !summary.is_unread
                    {
                        return Err(fixture_diagnostic("owner summary", test_error(format!(
                            "revision-unread fixture mismatch at index {index}: {summary:?}"
                        ))));
                    }
                }
                64..=95 => {
                    if !summary.read_state_explicit
                        || summary.unread_count != 0
                        || summary.has_unread_topic_revision
                        || summary.is_unread
                    {
                        return Err(fixture_diagnostic("owner summary", test_error(format!(
                            "read fixture mismatch at index {index}: {summary:?}"
                        ))));
                    }
                }
                _ => {
                    if summary.read_state_explicit
                        || summary.unread_count != REPLIES_PER_TOPIC
                        || !summary.has_unread_topic_revision
                        || !summary.is_unread
                    {
                        return Err(fixture_diagnostic("owner summary", test_error(format!(
                            "unseen fixture mismatch at index {index}: {summary:?}"
                        ))));
                    }
                }
            }
        }

        let sql = unread_summary_proof_sql(tenant_id, reader_id, &projection_ids);
        let natural_plan = explain_json(&context.db, &sql, true).await
            .map_err(|error| fixture_diagnostic("natural EXPLAIN", error))?;
        writeln!(std::io::stdout().lock(), "FORUM_READ_STATE_NATURAL_PLAN={natural_plan}")?;
        assert_plan_is_bounded(&natural_plan, PROJECTION_TOPIC_COUNT as i64)
            .map_err(|error| fixture_diagnostic("natural plan contract", error))?;

        execute(&context.db, "SET enable_seqscan = off").await?;
        let index_plan_result = async {
            let aggregate = explain_json(&context.db, &sql, false).await?;
            let topic_id = projection_ids[0];
            // The aggregate covers 100/128 topics, so PostgreSQL may correctly
            // prefer tenant-level scans and a hash/merge join. Prove index
            // capability with selective lookups at the actual owner predicates,
            // not a requirement that the aggregate planner choose a fixed path.
            let state = explain_json(&context.db, &format!(
                "SELECT last_read_position, last_read_revision FROM forum_topic_read_states
                 WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}' AND user_id = '{reader_id}'"
            ), true).await?;
            let reply = explain_json(&context.db, &format!(
                "SELECT id FROM forum_replies
                 WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}' AND status = 'approved'
                   AND position > {LAST_READ_REPLY_POSITION}
                 ORDER BY position LIMIT 1"
            ), true).await?;
            let revision = explain_json(&context.db, &format!(
                "SELECT id FROM forum_topic_revisions
                 WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}' AND id > 0
                 ORDER BY created_at DESC, id DESC LIMIT 1"
            ), true).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((aggregate, state, reply, revision))
        }.await;
        let reset_result = execute(&context.db, "RESET enable_seqscan").await;
        let (index_plan, state, reply, revision) = index_plan_result
            .map_err(|error| fixture_diagnostic("index EXPLAIN", error))?;
        reset_result?;
        writeln!(std::io::stdout().lock(), "FORUM_READ_STATE_INDEX_PLAN={index_plan}")?;
        writeln!(std::io::stdout().lock(), "FORUM_READ_STATE_INDEX_PROBES={}", serde_json::json!({
            "read_state": &state, "approved_reply": &reply, "topic_revision": &revision
        }))?;
        assert_index_probe(&state, "topic read-state lookup",
            &["forum_topic_read_states_pkey"], &["tenant_id", "topic_id", "user_id"])
            .map_err(|error| fixture_diagnostic("read-state index capability", error))?;
        assert_index_probe(&reply, "approved reply lookup",
            &["uq_forum_replies_tenant_topic_position", "idx_forum_replies_tenant_topic_deleted"],
            &["tenant_id", "topic_id", "position"])
            .map_err(|error| fixture_diagnostic("reply index capability", error))?;
        assert_index_probe(&revision, "topic revision lookup",
            &["idx_forum_topic_revisions_tenant_topic_created"], &["tenant_id", "topic_id"])
            .map_err(|error| fixture_diagnostic("revision index capability", error))?;

        Ok(())
    })
    .await
}

// All values in these stages are synthetic and fixture-owned. Keep the
// supervisor's redacted error and retain the original error for inspection,
// while emitting this deliberate owner-local diagnostic before cleanup.
fn fixture_diagnostic<E>(stage: &str, error: E) -> E
where
    E: std::fmt::Debug,
{
    // The diagnostic write must not replace the causal test error.
    if let Err(write_error) = writeln!(
        std::io::stderr().lock(),
        "Forum read-state {stage}: {error:?}"
    ) {
        tracing::warn!(%write_error, "unable to write synthetic Forum proof diagnostic");
    }
    error
}

async fn seed_concurrency_topic(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
) -> TestResult<Uuid> {
    let category_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    execute(
        db,
        format!(
            r#"
INSERT INTO forum_categories
    (id, tenant_id, moderated, topic_count, reply_count)
VALUES
    ('{category_id}', '{tenant_id}', FALSE, 0, 0);

INSERT INTO forum_topics
    (id, tenant_id, category_id, status, metadata, is_pinned, is_locked,
     reply_count, created_at, updated_at)
VALUES
    ('{topic_id}', '{tenant_id}', '{category_id}', 'open', '{{}}'::jsonb,
     FALSE, FALSE, 0, CURRENT_TIMESTAMP - INTERVAL '2 days',
     CURRENT_TIMESTAMP - INTERVAL '2 days');

INSERT INTO forum_replies
    (id, tenant_id, topic_id, status, position, created_at, updated_at)
SELECT
    md5('{topic_id}:reply:' || reply_no::text)::uuid,
    '{tenant_id}',
    '{topic_id}',
    'approved',
    reply_no,
    CURRENT_TIMESTAMP - INTERVAL '1 day' + reply_no * INTERVAL '1 second',
    CURRENT_TIMESTAMP - INTERVAL '1 day' + reply_no * INTERVAL '1 second'
FROM generate_series(1, {REPLIES_PER_TOPIC}) AS reply_no;

INSERT INTO forum_topic_revisions
    (tenant_id, topic_id, locale, title, slug, body, metadata,
     revision_reason, created_at)
SELECT
    '{tenant_id}',
    '{topic_id}',
    'en',
    'Concurrent read-state proof topic',
    NULL,
    'Revision ' || revision_no::text,
    '{{}}'::jsonb,
    'edit',
    CURRENT_TIMESTAMP - INTERVAL '12 hours' + revision_no * INTERVAL '1 second'
FROM generate_series(1, {REVISIONS_PER_TOPIC}) AS revision_no;
"#
        ),
    )
    .await?;
    Ok(topic_id)
}

async fn seed_production_sized_read_fixture(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    reader_id: Uuid,
) -> TestResult<(Uuid, Vec<Uuid>)> {
    let category_id = Uuid::new_v4();
    execute(
        db,
        format!(
            r#"
INSERT INTO tenants (id) VALUES ('{tenant_id}');
INSERT INTO users (id, tenant_id) VALUES ('{reader_id}', '{tenant_id}');
INSERT INTO forum_categories
    (id, tenant_id, moderated, topic_count, reply_count)
VALUES
    ('{category_id}', '{tenant_id}', FALSE, 0, 0);

INSERT INTO forum_topics
    (id, tenant_id, category_id, status, metadata, is_pinned, is_locked,
     reply_count, created_at, updated_at)
SELECT
    md5('{tenant_id}:topic:' || topic_no::text)::uuid,
    '{tenant_id}',
    '{category_id}',
    'open',
    '{{}}'::jsonb,
    FALSE,
    FALSE,
    0,
    CURRENT_TIMESTAMP - INTERVAL '2 days' + topic_no * INTERVAL '1 second',
    CURRENT_TIMESTAMP - INTERVAL '2 days' + topic_no * INTERVAL '1 second'
FROM generate_series(1, {TOPIC_COUNT}) AS topic_no;

INSERT INTO forum_replies
    (id, tenant_id, topic_id, status, position, created_at, updated_at)
SELECT
    md5(topic.id::text || ':reply:' || reply_no::text)::uuid,
    '{tenant_id}',
    topic.id,
    'approved',
    reply_no,
    CURRENT_TIMESTAMP - INTERVAL '1 day' + reply_no * INTERVAL '1 second',
    CURRENT_TIMESTAMP - INTERVAL '1 day' + reply_no * INTERVAL '1 second'
FROM forum_topics AS topic
CROSS JOIN generate_series(1, {REPLIES_PER_TOPIC}) AS reply_no
WHERE topic.tenant_id = '{tenant_id}';

INSERT INTO forum_topic_revisions
    (tenant_id, topic_id, locale, title, slug, body, metadata,
     revision_reason, created_at)
SELECT
    '{tenant_id}',
    topic.id,
    'en',
    'Read-state proof topic',
    NULL,
    'Revision ' || revision_no::text,
    '{{}}'::jsonb,
    'edit',
    CURRENT_TIMESTAMP - INTERVAL '12 hours' + revision_no * INTERVAL '1 second'
FROM forum_topics AS topic
CROSS JOIN generate_series(1, {REVISIONS_PER_TOPIC}) AS revision_no
WHERE topic.tenant_id = '{tenant_id}';

WITH ranked_topics AS (
    SELECT
        topic.id,
        row_number() OVER (ORDER BY topic.id) AS ordinal
    FROM forum_topics AS topic
    WHERE topic.tenant_id = '{tenant_id}'
), revision_marks AS (
    SELECT
        ranked.id,
        ranked.ordinal,
        latest.id AS latest_revision,
        previous.id AS previous_revision
    FROM ranked_topics AS ranked
    CROSS JOIN LATERAL (
        SELECT revision.id
        FROM forum_topic_revisions AS revision
        WHERE revision.tenant_id = '{tenant_id}'
          AND revision.topic_id = ranked.id
        ORDER BY revision.id DESC
        LIMIT 1
    ) AS latest
    CROSS JOIN LATERAL (
        SELECT revision.id
        FROM forum_topic_revisions AS revision
        WHERE revision.tenant_id = '{tenant_id}'
          AND revision.topic_id = ranked.id
        ORDER BY revision.id DESC
        OFFSET 1 LIMIT 1
    ) AS previous
)
INSERT INTO forum_topic_read_states
    (tenant_id, topic_id, user_id, last_read_position, last_read_revision,
     created_at, updated_at)
SELECT
    '{tenant_id}',
    mark.id,
    '{reader_id}',
    CASE WHEN mark.ordinal <= 32 THEN {LAST_READ_REPLY_POSITION} ELSE {REPLIES_PER_TOPIC} END,
    CASE
        WHEN mark.ordinal BETWEEN 33 AND 64 THEN mark.previous_revision
        ELSE mark.latest_revision
    END,
    CURRENT_TIMESTAMP,
    CURRENT_TIMESTAMP
FROM revision_marks AS mark
WHERE mark.ordinal <= 96;

ANALYZE forum_topics;
ANALYZE forum_replies;
ANALYZE forum_topic_revisions;
ANALYZE forum_topic_read_states;
"#
        ),
    )
    .await?;

    for (table, predicate, expected) in [
        ("forum_topics", "", TOPIC_COUNT as i64),
        (
            "forum_replies",
            " AND status = 'approved'",
            TOPIC_COUNT as i64 * REPLIES_PER_TOPIC,
        ),
        (
            "forum_topic_revisions",
            "",
            TOPIC_COUNT as i64 * REVISIONS_PER_TOPIC,
        ),
        ("forum_topic_read_states", "", 96),
    ] {
        let row = db.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres, format!("SELECT COUNT(*)::bigint AS value FROM {table} WHERE tenant_id = '{tenant_id}'{predicate}"),
        )).await?.ok_or_else(|| test_error("missing fixture cardinality"))?;
        assert_eq!(
            row.try_get::<i64>("", "value")?,
            expected,
            "{table} fixture cardinality"
        );
    }
    let rows = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT id
                   FROM forum_topics
                  WHERE tenant_id = '{tenant_id}'
                  ORDER BY id"
            ),
        ))
        .await?;
    let topic_ids = rows
        .into_iter()
        .map(|row| row.try_get::<Uuid>("", "id"))
        .collect::<Result<Vec<_>, _>>()?;
    if topic_ids.len() != TOPIC_COUNT {
        return Err(test_error(format!(
            "fixture created {} topics instead of {TOPIC_COUNT}",
            topic_ids.len()
        )));
    }
    Ok((category_id, topic_ids))
}

async fn latest_topic_revision(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT MAX(id)::bigint AS revision_id
                   FROM forum_topic_revisions
                  WHERE tenant_id = '{tenant_id}'
                    AND topic_id = '{topic_id}'"
            ),
        ))
        .await?
        .ok_or_else(|| test_error("latest topic revision query returned no row"))?;
    Ok(row.try_get("", "revision_id")?)
}

/// Proof-only mirror of the owner aggregate in `services/read_model_owner.rs`.
/// The static verifier binds the material query clauses to the owner source so
/// this EXPLAIN evidence cannot silently drift into a different policy query.
fn unread_summary_proof_sql(tenant_id: Uuid, user_id: Uuid, topic_ids: &[Uuid]) -> String {
    let topic_ids = topic_ids
        .iter()
        .map(|topic_id| format!("'{topic_id}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"
SELECT
    topic.id AS topic_id,
    state.user_id AS state_user_id,
    COALESCE(state.last_read_position, 0) AS last_read_position,
    COALESCE(state.last_read_revision, 0) AS last_read_revision,
    COUNT(DISTINCT unread_reply.id) AS unread_count,
    COUNT(DISTINCT unread_revision.id) AS unread_revision_count
FROM forum_topics topic
LEFT JOIN forum_topic_read_states state
  ON state.tenant_id = topic.tenant_id
 AND state.topic_id = topic.id
 AND state.user_id = '{user_id}'
LEFT JOIN forum_replies unread_reply
  ON unread_reply.tenant_id = topic.tenant_id
 AND unread_reply.topic_id = topic.id
 AND unread_reply.status = 'approved'
 AND (
      unread_reply.position > COALESCE(state.last_read_position, 0)
      OR unread_reply.updated_at > state.updated_at
 )
LEFT JOIN forum_topic_revisions unread_revision
  ON unread_revision.tenant_id = topic.tenant_id
 AND unread_revision.topic_id = topic.id
 AND unread_revision.id > COALESCE(state.last_read_revision, 0)
WHERE topic.tenant_id = '{tenant_id}'
  AND topic.deleted_at IS NULL
  AND topic.id IN ({topic_ids})
GROUP BY
    topic.id,
    state.user_id,
    state.last_read_position,
    state.last_read_revision
"#
    )
}

async fn explain_json(
    db: &sea_orm::DatabaseConnection,
    sql: &str,
    analyze: bool,
) -> TestResult<Value> {
    let options = if analyze {
        "ANALYZE, BUFFERS, COSTS OFF, FORMAT JSON"
    } else {
        "COSTS OFF, FORMAT JSON"
    };
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("EXPLAIN ({options}) {sql}"),
        ))
        .await?
        .ok_or_else(|| test_error("EXPLAIN JSON returned no row"))?;
    Ok(row.try_get("", "QUERY PLAN")?)
}

fn assert_plan_is_bounded(plan: &Value, expected_rows: i64) -> TestResult<()> {
    let root = plan
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("Plan"))
        .ok_or_else(|| test_error("EXPLAIN JSON is missing the root Plan"))?;
    let actual_rows = root
        .get("Actual Rows")
        .and_then(Value::as_i64)
        .ok_or_else(|| test_error("natural EXPLAIN plan is missing Actual Rows"))?;
    if actual_rows != expected_rows {
        return Err(test_error(format!(
            "natural unread aggregate plan returned {actual_rows} rows instead of {expected_rows}"
        )));
    }

    let mut nodes = Vec::new();
    collect_plan_nodes(root, &mut nodes);
    if nodes.iter().any(|node| {
        node.get("Parent Relationship")
            .and_then(Value::as_str)
            .is_some_and(|relationship| relationship == "SubPlan")
    }) {
        return Err(test_error(
            "unread aggregate plan contains a per-row SubPlan",
        ));
    }

    let relation_names = nodes
        .iter()
        .filter_map(|node| node.get("Relation Name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    for relation in [
        "forum_topics",
        "forum_topic_read_states",
        "forum_replies",
        "forum_topic_revisions",
    ] {
        if !relation_names.iter().any(|name| name == &relation) {
            return Err(test_error(format!(
                "natural unread aggregate plan is missing relation {relation}: {relation_names:?}"
            )));
        }
    }
    Ok(())
}

fn assert_index_probe(
    plan: &Value,
    label: &str,
    candidates: &[&str],
    keys: &[&str],
) -> TestResult<()> {
    let root = plan
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item.get("Plan"))
        .ok_or_else(|| test_error("index-capability EXPLAIN JSON is missing the root Plan"))?;
    assert_eq!(
        root.get("Actual Rows").and_then(Value::as_i64),
        Some(1),
        "{label} must return the seeded row"
    );
    let mut nodes = Vec::new();
    collect_plan_nodes(root, &mut nodes);
    let observed = nodes
        .iter()
        .filter_map(|node| {
            Some((
                node.get("Index Name")?.as_str()?,
                node.get("Index Cond")?.as_str()?,
            ))
        })
        .collect::<Vec<_>>();

    if !observed.iter().any(|(name, condition)| {
        candidates.contains(name) && keys.iter().all(|key| condition.contains(key))
    }) {
        return Err(test_error(format!(
            "index-capability probe {label} requires {candidates:?} with bound index conditions {keys:?}; observed {observed:?}"
        )));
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
