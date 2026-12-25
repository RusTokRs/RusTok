mod support;

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use support::TestResult;
use support::postgres::{execute, expect_foreign_key_rejected, with_owned_postgres_forum_db};

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_rejects_cross_tenant_forum_child_rows() -> TestResult<()> {
    with_owned_postgres_forum_db("tenant_children", |database| async move {
        exercise_constraints(&database.db).await
    })
    .await
}

async fn exercise_constraints(db: &DatabaseConnection) -> TestResult<()> {
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let topic_a = Uuid::new_v4();
    let topic_b = Uuid::new_v4();
    let reply_a = Uuid::new_v4();
    let translation = Uuid::new_v4();
    let body = Uuid::new_v4();

    execute(
        db,
        format!(
            r#"
INSERT INTO tenants (id) VALUES ('{tenant_a}'), ('{tenant_b}');
INSERT INTO forum_categories
    (id, tenant_id, moderated, topic_count, reply_count)
VALUES
    ('{category_a}', '{tenant_a}', FALSE, 0, 0),
    ('{category_b}', '{tenant_b}', FALSE, 0, 0)
"#
        ),
    )
    .await?;

    execute(
        db,
        format!(
            r#"
INSERT INTO forum_topics
    (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
VALUES
    ('{topic_a}', '{tenant_a}', '{category_a}', 'open', '{{}}', FALSE, FALSE, 0),
    ('{topic_b}', '{tenant_b}', '{category_b}', 'open', '{{}}', FALSE, FALSE, 0)
"#
        ),
    )
    .await?;

    execute(
        db,
        format!(
            r#"
INSERT INTO forum_replies
    (id, tenant_id, topic_id, status, position)
VALUES
    ('{reply_a}', '{tenant_a}', '{topic_a}', 'approved', 1)
"#
        ),
    )
    .await?;

    // A syntax/missing-column error cannot witness a tenant foreign key.
    assert!(
        expect_foreign_key_rejected(
            db,
            "SELECT no_such_fixture_column",
            "fk_forum_topic_translations_topic_tenant",
        )
        .await
        .is_err()
    );

    // Attempt exactly the same row twice with only its tenant changed. The
    // rejection must be the intended composite FK, not malformed fixture SQL.
    for (statement, constraint) in [
        (
            format!(
                "INSERT INTO forum_topic_translations (id, tenant_id, topic_id, locale, title, body) VALUES ('{translation}', '{{tenant}}', '{topic_a}', 'zh-Hant-HK', 'Valid', 'Body')"
            ),
            "fk_forum_topic_translations_topic_tenant",
        ),
        (
            format!(
                "INSERT INTO forum_reply_bodies (id, tenant_id, reply_id, locale, body) VALUES ('{body}', '{{tenant}}', '{reply_a}', 'zh-Hant-HK', 'Valid')"
            ),
            "fk_forum_reply_bodies_reply_tenant",
        ),
        (
            format!(
                "INSERT INTO forum_topic_channel_access (tenant_id, topic_id, channel_slug) VALUES ('{{tenant}}', '{topic_a}', 'public')"
            ),
            "fk_forum_topic_channel_access_topic_tenant",
        ),
    ] {
        expect_foreign_key_rejected(
            db,
            statement.replace("{tenant}", &tenant_b.to_string()),
            constraint,
        )
        .await?;
        execute(db, statement.replace("{tenant}", &tenant_a.to_string())).await?;
    }

    Ok(())
}
