#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;
#[path = "support/taxonomy_reads.rs"]
mod taxonomy_reads;

use rustok_forum as forum_under_test;

mod support;

use std::sync::Arc;

use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{CreateReplyInput, ReplyService};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use uuid::Uuid;

use support::postgres::{
    PostgresRejection, contend_forum_creates, execute, expect_postgres_rejected,
    with_owned_postgres_forum_db,
};
use support::{TestResult, test_error};
use taxonomy_reads::TestTaxonomy;

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_allocates_unique_contiguous_reply_positions() -> TestResult<()> {
    with_owned_postgres_forum_db("reply_positions", |context| async move {
        let seed = seed_forum(&context.db).await?;
        let mut taxonomy = TestTaxonomy::new();
        taxonomy.tenant = seed.tenant_id;
        taxonomy.category = seed.category_id;
        taxonomy.parent_projection = Some([(seed.category_id, None)].into_iter().collect());
        taxonomy.require_transaction = true;
        let taxonomy = Arc::new(taxonomy);
        contend_forum_creates(&context, seed.tenant_id, |index, db| {
            let taxonomy = taxonomy.clone();
            async move {
                ReplyService::new(db.clone(), event_bus(db))
                    .with_settings_providers(posting_cooldown::zero_cooldown_providers())
                    .with_taxonomy_port(taxonomy)
                    .create(
                        rustok_api::StorageScope::try_from(seed.tenant_id).expect("fixture storage"),
                        SecurityContext::new(UserRole::Customer, Some(seed.authors[index])),
                        seed.topic_id,
                        reply_input(&format!("concurrent reply {index}")),
                    )
                    .await?;
                Ok(())
            }
        }).await?;
        assert_eq!(next_position(&context.db, seed).await?, 9);

        let positions = query_positions(&context.db, seed.tenant_id, seed.topic_id).await?;
        let expected = (1_i64..=8).collect::<Vec<_>>();
        if positions != expected {
            return Err(test_error(format!(
                "reply positions are not unique and contiguous: {positions:?}"
            )));
        }

        let direct = seed_forum(&context.db).await?;
        let first_reply_id = Uuid::new_v4();
        let second_reply_id = Uuid::new_v4();
        execute(
            &context.db,
            format!(
                "INSERT INTO forum_replies
                    (id, tenant_id, topic_id, status, position)
                 VALUES
                    ('{first_reply_id}', '{}', '{}', 'approved', 777),
                    ('{second_reply_id}', '{}', '{}', 'approved', 777)",
                direct.tenant_id, direct.topic_id, direct.tenant_id, direct.topic_id,
            ),
        )
        .await?;

        let direct_positions =
            query_positions(&context.db, direct.tenant_id, direct.topic_id).await?;
        if direct_positions != vec![1, 2] {
            return Err(test_error(format!(
                "database allocator did not normalize direct inserts: {direct_positions:?}"
            )));
        }

        // A query error unrelated to the position constraint is not evidence.
        assert!(expect_postgres_rejected(
            &context.db,
            "SELECT no_such_fixture_column",
            PostgresRejection::Unique("uq_forum_replies_tenant_topic_position"),
        ).await.is_err());
        expect_postgres_rejected(
            &context.db,
            format!(
                "UPDATE forum_replies
                 SET position = 1
                 WHERE tenant_id = '{}' AND id = '{second_reply_id}'",
                direct.tenant_id
            ),
            PostgresRejection::Unique("uq_forum_replies_tenant_topic_position"),
        )
        .await?;

        assert_eq!(query_positions(&context.db, direct.tenant_id, direct.topic_id).await?, vec![1, 2]);
        assert_eq!(next_position(&context.db, direct).await?, 3);

        expect_postgres_rejected(
            &context.db,
            format!(
                "UPDATE forum_replies
                 SET position = 0
                 WHERE tenant_id = '{}' AND id = '{first_reply_id}'",
                direct.tenant_id
            ),
            PostgresRejection::Check("chk_forum_replies_position_positive"),
        )
        .await?;

        assert_eq!(query_positions(&context.db, direct.tenant_id, direct.topic_id).await?, vec![1, 2]);
        assert_eq!(next_position(&context.db, direct).await?, 3);
        let third = Uuid::new_v4();
        execute(&context.db, format!("INSERT INTO forum_replies (id, tenant_id, topic_id, status, position) VALUES ('{third}', '{}', '{}', 'approved', 777)", direct.tenant_id, direct.topic_id)).await?;
        assert_eq!(query_positions(&context.db, direct.tenant_id, direct.topic_id).await?, vec![1, 2, 3]);
        assert_eq!(next_position(&context.db, direct).await?, 4);
        Ok(())
    })
    .await
}

#[derive(Clone, Copy)]
struct ForumSeed {
    tenant_id: Uuid,
    category_id: Uuid,
    topic_id: Uuid,
    authors: [Uuid; 8],
}

async fn seed_forum(db: &sea_orm::DatabaseConnection) -> TestResult<ForumSeed> {
    let seed = ForumSeed {
        tenant_id: Uuid::new_v4(),
        category_id: Uuid::new_v4(),
        topic_id: Uuid::new_v4(),
        authors: std::array::from_fn(|_| Uuid::new_v4()),
    };
    execute(
        db,
        format!("INSERT INTO tenants (id) VALUES ('{}')", seed.tenant_id),
    )
    .await?;
    for author in seed.authors {
        execute(
            db,
            format!(
                "INSERT INTO users (id, tenant_id) VALUES ('{author}', '{}')",
                seed.tenant_id
            ),
        )
        .await?;
    }
    execute(
        db,
        format!(
            "INSERT INTO forum_categories
                (id, tenant_id, moderated, topic_count, reply_count)
             VALUES
                ('{}', '{}', FALSE, 1, 0);
             INSERT INTO forum_topics
                (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
             VALUES
                ('{}', '{}', '{}', 'open', '{{}}', FALSE, FALSE, 0);",
            seed.category_id, seed.tenant_id, seed.topic_id, seed.tenant_id, seed.category_id,
        ),
    )
    .await?;
    Ok(seed)
}

async fn next_position(db: &sea_orm::DatabaseConnection, seed: ForumSeed) -> TestResult<i64> {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT next_reply_position AS value FROM forum_topics WHERE tenant_id = $1 AND id = $2",
        [seed.tenant_id.into(), seed.topic_id.into()],
    )).await?.ok_or_else(|| test_error("topic allocator disappeared"))?;
    Ok(row.try_get("", "value")?)
}

async fn query_positions(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    topic_id: Uuid,
) -> TestResult<Vec<i64>> {
    let rows = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT position::bigint AS value
                 FROM forum_replies
                 WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}'
                 ORDER BY position"
            ),
        ))
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| row.try_get("", "value"))
        .collect::<Result<Vec<i64>, _>>()?)
}

fn event_bus(db: sea_orm::DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db)))
}

fn reply_input(content: &str) -> CreateReplyInput {
    CreateReplyInput {
        locale: "en".to_string(),
        content: rustok_api::RichTextDocument::single_paragraph(content),
        parent_reply_id: None,
    }
}
