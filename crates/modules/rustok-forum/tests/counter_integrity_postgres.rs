#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;
#[path = "support/taxonomy_reads.rs"]
mod taxonomy_reads;

use rustok_forum as forum_under_test;

mod support;

use std::sync::Arc;

use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{CreateReplyInput, CreateTopicInput, ReplyService, TopicService};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use uuid::Uuid;

use support::postgres::{contend_forum_creates, execute, with_owned_postgres_forum_db};
use support::{TestResult, test_error};
use taxonomy_reads::TestTaxonomy;

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn concurrent_replies_preserve_atomic_counters() -> TestResult<()> {
    with_owned_postgres_forum_db("atomic_counters", |context| async move {
        let tenant_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        let topic_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();

        execute(
            &context.db,
            format!(
                "INSERT INTO tenants (id) VALUES ('{tenant_id}');
                 INSERT INTO users (id, tenant_id) VALUES ('{author_id}', '{tenant_id}');
                 INSERT INTO forum_categories
                    (id, tenant_id, moderated, topic_count, reply_count)
                 VALUES
                    ('{category_id}', '{tenant_id}', FALSE, 1, 0);
                 INSERT INTO forum_topics
                    (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
                 VALUES
                    ('{topic_id}', '{tenant_id}', '{category_id}', 'open', '{{}}', FALSE, FALSE, 0);"
            ),
        )
        .await?;
        let taxonomy = taxonomy_fixture(tenant_id, category_id);
        contend_forum_creates(&context, tenant_id, |index, db| {
            let taxonomy = taxonomy.clone();
            async move {
                ReplyService::new(db.clone(), event_bus(db))
                    .with_settings_providers(posting_cooldown::zero_cooldown_providers())
                    .with_taxonomy_port(taxonomy)
                    .create(
                        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                        SecurityContext::new(UserRole::Customer, Some(author_id)),
                        topic_id,
                        CreateReplyInput {
                            locale: "en".to_string(),
                            content: rustok_api::RichTextDocument::single_paragraph(format!("concurrent reply {index}")),
                            parent_reply_id: None,
                        },
                    )
                    .await?;
                Ok(())
            }
        }).await?;
        assert_eq!(scalar_i64(&context.db, format!("SELECT COUNT(*)::bigint AS value FROM forum_replies WHERE tenant_id = '{tenant_id}' AND topic_id = '{topic_id}' AND author_id = '{author_id}' AND status = 'approved'")).await?, 8);
        assert_eq!(scalar_i64(&context.db, format!("SELECT COUNT(*)::bigint AS value FROM sys_events WHERE tenant_id = '{tenant_id}' AND event_type = 'forum.topic.replied'")).await?, 8);

        let topic_count = scalar_i64(
            &context.db,
            format!(
                "SELECT reply_count::bigint AS value FROM forum_topics WHERE id = '{topic_id}'"
            ),
        )
        .await?;
        let category_count = scalar_i64(
            &context.db,
            format!(
                "SELECT reply_count::bigint AS value FROM forum_categories WHERE id = '{category_id}'"
            ),
        )
        .await?;
        let user_count = scalar_i64(
            &context.db,
            format!(
                "SELECT reply_count::bigint AS value
                   FROM forum_user_stats
                  WHERE tenant_id = '{tenant_id}' AND user_id = '{author_id}'"
            ),
        )
        .await?;

        if topic_count != 8 || category_count != 8 || user_count != 8 {
            return Err(test_error(format!(
                "lost counter update: topic={topic_count}, category={category_count}, user={user_count}, expected=8"
            )));
        }
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn concurrent_topics_preserve_atomic_counters() -> TestResult<()> {
    with_owned_postgres_forum_db("atomic_topic_counters", |context| async move {
        let tenant_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();

        execute(
            &context.db,
            format!(
                "INSERT INTO tenants (id) VALUES ('{tenant_id}');
                 INSERT INTO users (id, tenant_id) VALUES ('{author_id}', '{tenant_id}');
                 INSERT INTO forum_categories
                    (id, tenant_id, moderated, topic_count, reply_count)
                 VALUES
                    ('{category_id}', '{tenant_id}', FALSE, 0, 0);"
            ),
        )
        .await?;
        let taxonomy = taxonomy_fixture(tenant_id, category_id);
        contend_forum_creates(&context, tenant_id, |index, db| {
            let taxonomy = taxonomy.clone();
            async move {
                TopicService::new(db.clone(), event_bus(db))
                    .with_settings_providers(posting_cooldown::zero_cooldown_providers())
                    .with_taxonomy_port(taxonomy)
                    .create(
                        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                        SecurityContext::new(UserRole::Customer, Some(author_id)),
                        CreateTopicInput {
                            locale: "en".to_string(),
                            category_id,
                            title: format!("Concurrent topic {index}"),
                            slug: Some(format!("concurrent-topic-{index}")),
                            body: rustok_api::RichTextDocument::single_paragraph("Body"),
                            metadata: serde_json::json!({}),
                            tags: vec![],
                            channel_slugs: None,
                        },
                    )
                    .await?;
                Ok(())
            }
        }).await?;
        assert_eq!(scalar_i64(&context.db, format!("SELECT COUNT(*)::bigint AS value FROM forum_topics WHERE tenant_id = '{tenant_id}' AND category_id = '{category_id}' AND author_id = '{author_id}' AND status = 'open'")).await?, 8);
        assert_eq!(scalar_i64(&context.db, format!("SELECT COUNT(*)::bigint AS value FROM sys_events WHERE tenant_id = '{tenant_id}' AND event_type = 'forum.topic.created'")).await?, 8);

        let category_count = scalar_i64(
            &context.db,
            format!(
                "SELECT topic_count::bigint AS value FROM forum_categories WHERE id = '{category_id}'"
            ),
        )
        .await?;
        let user_count = scalar_i64(
            &context.db,
            format!(
                "SELECT topic_count::bigint AS value
                   FROM forum_user_stats
                  WHERE tenant_id = '{tenant_id}' AND user_id = '{author_id}'"
            ),
        )
        .await?;

        if category_count != 8 || user_count != 8 {
            return Err(test_error(format!(
                "lost topic counter update: category={category_count}, user={user_count}, expected=8"
            )));
        }
        Ok(())
    })
    .await
}

// Forum owns the commands and counters, while Taxonomy provides the category
// read contract. Require the actual borrowed transaction on every provider read.
fn taxonomy_fixture(tenant_id: Uuid, category_id: Uuid) -> Arc<TestTaxonomy> {
    let mut taxonomy = TestTaxonomy::new();
    taxonomy.tenant = tenant_id;
    taxonomy.category = category_id;
    taxonomy.parent_projection = Some([(category_id, None)].into_iter().collect());
    taxonomy.require_transaction = true;
    Arc::new(taxonomy)
}

fn event_bus(db: sea_orm::DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db)))
}

async fn scalar_i64(db: &sea_orm::DatabaseConnection, sql: impl Into<String>) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.into(),
        ))
        .await?
        .ok_or_else(|| test_error("scalar query returned no row"))?;
    Ok(row.try_get("", "value")?)
}
