mod support;

use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use support::TestResult;
use support::postgres::{
    PostgresRejection, execute, expect_postgres_rejected, with_owned_postgres_forum_db,
};

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_rejects_cross_tenant_forum_core_relations() -> TestResult<()> {
    with_owned_postgres_forum_db("tenant_core", |database| async move {
        exercise_tenant_constraints(&database.db).await
    })
    .await
}

async fn exercise_tenant_constraints(db: &DatabaseConnection) -> TestResult<()> {
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let parent_b = Uuid::new_v4();
    let translation = Uuid::new_v4();
    let topic_a = Uuid::new_v4();
    let topic_b = Uuid::new_v4();
    let reply_a = Uuid::new_v4();
    let child = Uuid::new_v4();
    let author_a = Uuid::new_v4();
    let author_b = Uuid::new_v4();

    execute(
        db,
        format!(
            r#"
INSERT INTO tenants (id) VALUES ('{tenant_a}'), ('{tenant_b}');
INSERT INTO users (id, tenant_id) VALUES ('{author_a}', '{tenant_a}'), ('{author_b}', '{tenant_b}');
INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key, revision)
VALUES
    ('{category_a}', '{tenant_a}', 'category', 'module', 'forum', 'cat-a', 1),
    ('{category_b}', '{tenant_b}', 'category', 'module', 'forum', 'cat-b', 1),
    ('{parent_b}', '{tenant_b}', 'category', 'module', 'forum', 'parent-b', 1);
INSERT INTO forum_categories (id, tenant_id, moderated, topic_count, reply_count)
VALUES
    ('{category_a}', '{tenant_a}', FALSE, 0, 0),
    ('{category_b}', '{tenant_b}', FALSE, 0, 0),
    ('{parent_b}', '{tenant_b}', FALSE, 0, 0);
"#
        ),
    )
    .await?;

    reject_without_effect(db, format!("INSERT INTO taxonomy_category_hierarchy (tenant_id, term_id, parent_term_id, position) VALUES ('{tenant_b}', '{category_b}', '{category_a}', 0)"), PostgresRejection::Trigger("taxonomy Category parent is missing, not a Category, or uses another scope")).await?;
    execute(db, format!("INSERT INTO taxonomy_category_hierarchy (tenant_id, term_id, parent_term_id, position) VALUES ('{tenant_b}', '{category_b}', '{parent_b}', 0)")).await?;

    reject_without_effect(db, format!("INSERT INTO taxonomy_term_translations (id, term_id, tenant_id, locale, name, slug, revision) VALUES ('{translation}', '{category_a}', '{tenant_b}', 'en-US', 'Valid', 'valid', 1)"), PostgresRejection::ForeignKey("fk_taxonomy_term_translations_tenant_term")).await?;
    execute(db, format!("INSERT INTO taxonomy_term_translations (id, term_id, tenant_id, locale, name, slug, revision) VALUES ('{translation}', '{category_a}', '{tenant_a}', 'en-US', 'Valid', 'valid', 1)")).await?;

    reject_without_effect(db, format!("INSERT INTO forum_topics (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count) VALUES ('{topic_b}', '{tenant_b}', '{category_a}', 'open', '{{}}', FALSE, FALSE, 0)"), PostgresRejection::ForeignKey("fk_forum_topics_category_tenant")).await?;
    execute(db, format!(r#"
INSERT INTO forum_topics (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
VALUES
    ('{topic_a}', '{tenant_a}', '{category_a}', 'open', '{{}}', FALSE, FALSE, 0),
    ('{topic_b}', '{tenant_b}', '{category_b}', 'open', '{{}}', FALSE, FALSE, 0);
"#)).await?;

    // The position allocator refuses an absent tenant/topic before its FK.
    reject_without_effect(db, format!("INSERT INTO forum_replies (id, tenant_id, topic_id, author_id, status, position) VALUES ('{reply_a}', '{tenant_b}', '{topic_a}', '{author_b}', 'approved', 1)"), PostgresRejection::Trigger("forum reply topic does not exist in tenant")).await?;
    execute(db, format!("INSERT INTO forum_replies (id, tenant_id, topic_id, author_id, status, position) VALUES ('{reply_a}', '{tenant_a}', '{topic_a}', '{author_a}', 'approved', 1)")).await?;

    reject_without_effect(db, format!("INSERT INTO forum_replies (id, tenant_id, topic_id, parent_reply_id, author_id, status, position) VALUES ('{child}', '{tenant_b}', '{topic_b}', '{reply_a}', '{author_b}', 'approved', 1)"), PostgresRejection::ForeignKey("fk_forum_replies_parent_reply_tenant")).await?;
    execute(db, format!("INSERT INTO forum_replies (id, tenant_id, topic_id, parent_reply_id, author_id, status, position) VALUES ('{child}', '{tenant_a}', '{topic_a}', '{reply_a}', '{author_a}', 'approved', 2)")).await?;

    let counts = core_counts(db).await?;
    assert_eq!(
        &counts[..4],
        &[1, 1, 2, 2],
        "valid hierarchy, translation, topics and replies must persist"
    );
    Ok(())
}

async fn reject_without_effect(
    db: &DatabaseConnection,
    sql: String,
    rejection: PostgresRejection<'_>,
) -> TestResult<()> {
    let before = core_counts(db).await?;
    expect_postgres_rejected(db, sql, rejection).await?;
    assert_eq!(
        core_counts(db).await?,
        before,
        "rejected core row must leave no writes, outbox events or reply allocation"
    );
    Ok(())
}

async fn core_counts(db: &DatabaseConnection) -> TestResult<[i64; 6]> {
    let counts = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            r#"
SELECT
    (SELECT COUNT(*) FROM taxonomy_category_hierarchy) AS hierarchy,
    (SELECT COUNT(*) FROM taxonomy_term_translations) AS translations,
    (SELECT COUNT(*) FROM forum_topics) AS topics,
    (SELECT COUNT(*) FROM forum_replies) AS replies,
    (SELECT COUNT(*) FROM sys_events) AS events,
    (SELECT COALESCE(SUM(next_reply_position), 0)::bigint FROM forum_topics) AS positions
"#,
        ))
        .await?
        .expect("core count row");
    Ok([
        counts.try_get("", "hierarchy")?,
        counts.try_get("", "translations")?,
        counts.try_get("", "topics")?,
        counts.try_get("", "replies")?,
        counts.try_get("", "events")?,
        counts.try_get("", "positions")?,
    ])
}
