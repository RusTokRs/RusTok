mod support;

use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use support::TestResult;
use support::postgres::{
    PostgresRejection, execute, expect_postgres_rejected, with_owned_postgres_forum_db,
};

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_rejects_cross_tenant_forum_relation_rows() -> TestResult<()> {
    with_owned_postgres_forum_db("tenant_relations", |database| async move {
        exercise_relation_constraints(&database.db).await
    })
    .await
}

async fn exercise_relation_constraints(db: &DatabaseConnection) -> TestResult<()> {
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let topic_a = Uuid::new_v4();
    let topic_a2 = Uuid::new_v4();
    let topic_b = Uuid::new_v4();
    let reply_a = Uuid::new_v4();
    let reply_a2 = Uuid::new_v4();
    let reply_b = Uuid::new_v4();
    let term_a = Uuid::new_v4();
    let term_b = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let foreign_user_id = Uuid::new_v4();
    let author_a = Uuid::new_v4();
    let author_b = Uuid::new_v4();

    execute(
        db,
        format!(
            r#"
INSERT INTO tenants (id) VALUES ('{tenant_a}'), ('{tenant_b}');
INSERT INTO users (id, tenant_id) VALUES
    ('{user_id}', '{tenant_a}'), ('{foreign_user_id}', '{tenant_b}'),
    ('{author_a}', '{tenant_a}'), ('{author_b}', '{tenant_b}');
INSERT INTO forum_categories
    (id, tenant_id, moderated, topic_count, reply_count)
VALUES
    ('{category_a}', '{tenant_a}', FALSE, 0, 0),
    ('{category_b}', '{tenant_b}', FALSE, 0, 0);

INSERT INTO forum_topics
    (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
VALUES
    ('{topic_a}', '{tenant_a}', '{category_a}', 'open', '{{}}', FALSE, FALSE, 0),
    ('{topic_a2}', '{tenant_a}', '{category_a}', 'open', '{{}}', FALSE, FALSE, 0),
    ('{topic_b}', '{tenant_b}', '{category_b}', 'open', '{{}}', FALSE, FALSE, 0);

INSERT INTO forum_replies
    (id, tenant_id, topic_id, author_id, status, position)
VALUES
    ('{reply_a}', '{tenant_a}', '{topic_a}', '{author_a}', 'approved', 1),
    ('{reply_a2}', '{tenant_a}', '{topic_a2}', '{author_a}', 'approved', 1),
    ('{reply_b}', '{tenant_b}', '{topic_b}', '{author_b}', 'approved', 1);

INSERT INTO taxonomy_terms
    (id, tenant_id, kind, scope_type, scope_value, canonical_key, revision)
VALUES
    ('{term_a}', '{tenant_a}', 'tag', 'module', 'forum', 'tenant-a-tag', 1),
    ('{term_b}', '{tenant_b}', 'tag', 'module', 'forum', 'tenant-b-tag', 1);
"#
        ),
    )
    .await?;

    async fn count_events(db: &DatabaseConnection) -> Result<i64, sea_orm::DbErr> {
        db.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM sys_events",
        ))
        .await?
        .expect("event count row")
        .try_get("", "count")
    }
    let events_before = count_events(db).await?;

    // Solutions have owner trigger guards before the composite FK checks.
    // Other relation failures must identify the exact FK, not an unrelated
    // database failure. Every foreign tenant, user and term exists.
    for (sql, expected) in [
        (
            format!(
                "INSERT INTO forum_topic_votes (topic_id, user_id, tenant_id, value) VALUES ('{topic_a}', '{foreign_user_id}', '{tenant_b}', 1)"
            ),
            PostgresRejection::ForeignKey("fk_forum_topic_votes_topic_tenant"),
        ),
        (
            format!(
                "INSERT INTO forum_reply_votes (reply_id, user_id, tenant_id, value) VALUES ('{reply_a}', '{foreign_user_id}', '{tenant_b}', 1)"
            ),
            PostgresRejection::ForeignKey("fk_forum_reply_votes_reply_tenant"),
        ),
        (
            format!(
                "INSERT INTO forum_category_subscriptions (category_id, user_id, tenant_id) VALUES ('{category_a}', '{foreign_user_id}', '{tenant_b}')"
            ),
            PostgresRejection::ForeignKey("fk_forum_category_subscriptions_category_tenant"),
        ),
        (
            format!(
                "INSERT INTO forum_topic_subscriptions (topic_id, user_id, tenant_id) VALUES ('{topic_a}', '{foreign_user_id}', '{tenant_b}')"
            ),
            PostgresRejection::ForeignKey("fk_forum_topic_subscriptions_topic_tenant"),
        ),
        (
            format!(
                "INSERT INTO forum_solutions (topic_id, tenant_id, reply_id) VALUES ('{topic_a}', '{tenant_b}', '{reply_b}')"
            ),
            PostgresRejection::Trigger("forum solution topic is unavailable"),
        ),
        (
            format!(
                "INSERT INTO forum_solutions (topic_id, tenant_id, reply_id) VALUES ('{topic_a}', '{tenant_a}', '{reply_a2}')"
            ),
            PostgresRejection::Trigger(
                "forum solution requires an active topic and approved reply",
            ),
        ),
        (
            format!(
                "INSERT INTO forum_topic_tags (id, topic_id, term_id, tenant_id) VALUES ('{}', '{topic_a}', '{term_b}', '{tenant_b}')",
                Uuid::new_v4()
            ),
            PostgresRejection::ForeignKey("fk_forum_topic_tags_topic_tenant"),
        ),
        (
            format!(
                "INSERT INTO forum_topic_tags (id, topic_id, term_id, tenant_id) VALUES ('{}', '{topic_a}', '{term_b}', '{tenant_a}')",
                Uuid::new_v4()
            ),
            PostgresRejection::ForeignKey("fk_forum_topic_tags_term_tenant"),
        ),
    ] {
        expect_postgres_rejected(db, sql, expected).await?;
    }

    assert_eq!(
        count_events(db).await?,
        events_before,
        "rejected rows must not emit events"
    );
    assert_eq!(
        relation_counts(db).await?,
        [0; 6],
        "rejected relations must leave no rows"
    );

    execute(
        db,
        format!(
            r#"
INSERT INTO forum_topic_votes (topic_id, user_id, tenant_id, value)
VALUES ('{topic_a}', '{user_id}', '{tenant_a}', 1);
INSERT INTO forum_reply_votes (reply_id, user_id, tenant_id, value)
VALUES ('{reply_a}', '{user_id}', '{tenant_a}', 1);
INSERT INTO forum_category_subscriptions (category_id, user_id, tenant_id)
VALUES ('{category_a}', '{user_id}', '{tenant_a}');
INSERT INTO forum_topic_subscriptions (topic_id, user_id, tenant_id)
VALUES ('{topic_a}', '{user_id}', '{tenant_a}');
INSERT INTO forum_solutions (topic_id, tenant_id, reply_id)
VALUES ('{topic_a}', '{tenant_a}', '{reply_a}');
INSERT INTO forum_topic_tags (id, topic_id, term_id, tenant_id)
VALUES ('{}', '{topic_a}', '{term_a}', '{tenant_a}');
"#,
            Uuid::new_v4()
        ),
    )
    .await?;

    assert_eq!(
        relation_counts(db).await?,
        [1; 6],
        "every valid relation must be stored"
    );
    Ok(())
}

async fn relation_counts(db: &DatabaseConnection) -> TestResult<[i64; 6]> {
    let counts = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            r#"
SELECT
    (SELECT COUNT(*) FROM forum_topic_votes) AS topic_votes,
    (SELECT COUNT(*) FROM forum_reply_votes) AS reply_votes,
    (SELECT COUNT(*) FROM forum_category_subscriptions) AS category_subscriptions,
    (SELECT COUNT(*) FROM forum_topic_subscriptions) AS topic_subscriptions,
    (SELECT COUNT(*) FROM forum_solutions) AS solutions,
    (SELECT COUNT(*) FROM forum_topic_tags) AS topic_tags
"#,
        ))
        .await?
        .expect("relation count row");
    Ok([
        counts.try_get("", "topic_votes")?,
        counts.try_get("", "reply_votes")?,
        counts.try_get("", "category_subscriptions")?,
        counts.try_get("", "topic_subscriptions")?,
        counts.try_get("", "solutions")?,
        counts.try_get("", "topic_tags")?,
    ])
}
