#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;
mod support;

use rustok_api::StorageScope;
use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumReplyRangeMoveService, MoveForumReplyRangeInput, ReplyService, TopicService,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use std::sync::Arc;
use support::{TestResult, postgres::PostgresForumTestDb};
use uuid::Uuid;

#[tokio::test]
async fn postgres_range_move_transfers_solution_without_duplicate_cascade() -> TestResult<()> {
    let Some(database) = PostgresForumTestDb::setup("range_solution").await? else {
        return Ok(());
    };
    let outcome = async {
        let db = &database.db;
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "INSERT INTO tenants (id) VALUES ('{tenant_id}');
             INSERT INTO users (id, tenant_id) VALUES ('{actor_id}', '{tenant_id}');"
        )).await?;
        let admin = SecurityContext::new(UserRole::Admin, Some(actor_id));
        let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let category = CategoryService::new(db.clone()).create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), admin.clone(), CreateCategoryInput {
                locale: "en".into(), name: "Range move".into(), slug: "range-move".into(),
                description: None, icon: None, color: None, parent_id: None,
                position: Some(0), moderated: false,
            },
        ).await?;
        let topics = TopicService::new(db.clone(), bus.clone())
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        let mut ids = Vec::new();
        for slug in ["range-source", "range-target"] {
            ids.push(topics.create(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), admin.clone(), CreateTopicInput {
                locale: "en".into(), category_id: category.id, title: slug.replace('-', " "),
                slug: Some(slug.into()),
                body: rustok_api::RichTextDocument::single_paragraph("Range move fixture"),
                metadata: serde_json::json!({}), tags: Vec::new(), channel_slugs: None,
            }).await?.id);
        }
        let replies = ReplyService::new(db.clone(), bus.clone())
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        let mut reply_ids = Vec::new();
        for content in ["Keep this reply", "Move the accepted solution"] {
            reply_ids.push(replies.create(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), admin.clone(), ids[0], CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph(content),
                parent_reply_id: None,
            }).await?.id);
        }
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO forum_solutions (topic_id, tenant_id, reply_id, marked_by_user_id, marked_at)
             VALUES ($1, $2, $3, $4, '2026-01-01T00:00:00Z')",
            vec![ids[0].into(), tenant_id.into(), reply_ids[1].into(), actor_id.into()],
        )).await?;
        let service = ForumReplyRangeMoveService::new(db.clone(), bus, StorageScope::try_from(tenant_id)?);
        let input = MoveForumReplyRangeInput {
            operation_id: Uuid::new_v4(), target_topic_id: ids[1],
            start_position: 2, end_position: 2, reason: "Transfer solution".into(),
        };
        let result = service.move_reply_range(ids[0], admin.clone(), input.clone()).await?;
        assert_eq!(result.moved_solution_reply_id, Some(reply_ids[1]));
        assert_eq!(result.source_resulting_solution_reply_id, None);
        assert_eq!(result.target_resulting_solution_reply_id, Some(reply_ids[1]));
        assert_eq!(result.source_resulting_published_reply_count, 1);
        assert_eq!(result.target_resulting_published_reply_count, 1);
        assert_eq!(result, service.move_reply_range(ids[0], admin, input).await?);
        let rows = db.query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT topic_id, reply_id, marked_by_user_id,
                    marked_at = '2026-01-01T00:00:00Z'::timestamptz AS original_time
             FROM forum_solutions WHERE tenant_id = $1",
            vec![tenant_id.into()],
        )).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<Uuid>("", "topic_id")?, ids[1]);
        assert_eq!(rows[0].try_get::<Uuid>("", "reply_id")?, reply_ids[1]);
        assert_eq!(rows[0].try_get::<Uuid>("", "marked_by_user_id")?, actor_id);
        assert!(rows[0].try_get::<bool>("", "original_time")?);
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }.await;
    database.cleanup().await?;
    outcome
}
