//! Import aggregate regression: keep the same stored counter contract as ordinary archival.
use super::*;
use crate::entities::{forum_category, forum_user_stat};
use rustok_core::MigrationSource;
use sea_orm::{ActiveModelTrait, ConnectOptions, Database, TransactionTrait};
use sea_orm_migration::SchemaManager;

#[tokio::test]
async fn finalized_import_reconciles_archived_thread_but_keeps_nonarchived_counts() {
    let mut options = ConnectOptions::new("sqlite::memory:".to_string());
    options.max_connections(1);
    let db = Database::connect(options).await.unwrap();
    let manager = SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    for migration in rustok_taxonomy::TaxonomyModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (id TEXT NOT NULL PRIMARY KEY, tenant_id TEXT NOT NULL)",
    )
    .await
    .unwrap();
    crate::field_cache_test_support::create_field_definition_cache_generation_table(&manager)
        .await
        .expect("Flex cache generation migration prerequisite");
    for migration in crate::ForumModule.migrations() {
        migration.up(&manager).await.unwrap();
    }

    for status in [
        TopicStatus::Open,
        TopicStatus::Pending,
        TopicStatus::Closed,
        TopicStatus::Archived,
    ] {
        let tenant = Uuid::new_v4();
        let category = Uuid::new_v4();
        let topic_id = Uuid::new_v4();
        let topic_author = Uuid::new_v4();
        let reply_author = Uuid::new_v4();
        let now = Utc::now();
        let txn = db.begin().await.unwrap();

        rustok_api::StorageScope::try_from(tenant)
            .expect("fixture storage")
            .insert_on::<forum_category::Entity>(
                &txn,
                [forum_category::Model {
                    id: category,
                    moderated: false,
                    topic_count: 0,
                    reply_count: 0,
                    created_at: now.into(),
                    updated_at: now.into(),
                }],
            )
            .await
            .unwrap();

        // One unrelated open topic and reply share the reply author. Its
        // contribution must survive reconciliation of the imported thread.
        for (id, author) in [(Uuid::new_v4(), reply_author), (topic_id, topic_author)] {
            forum_topic::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant),
                category_id: Set(category),
                author_id: Set(Some(author)),
                status: Set(TopicStatus::Open),
                metadata: Set(serde_json::json!({})),
                is_pinned: Set(false),
                is_locked: Set(false),
                reply_count: Set(0),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
                last_reply_at: Set(None),
            }
            .insert(&txn)
            .await
            .unwrap();
            CategoryService::adjust_counters_in_tx(
                &txn,
                crate::services::storage_scope(tenant).unwrap(),
                category,
                1,
                0,
            )
            .await
            .unwrap();
            UserStatsService::adjust_topic_count_in_tx(&txn, tenant, Some(author), 1)
                .await
                .unwrap();
            forum_reply::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant),
                topic_id: Set(id),
                author_id: Set(Some(reply_author)),
                parent_reply_id: Set(None),
                status: Set(ReplyStatus::Approved),
                position: Set(1),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await
            .unwrap();
            TopicService::adjust_reply_count_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                id,
                1,
            )
            .await
            .unwrap();
            CategoryService::adjust_counters_in_tx(
                &txn,
                crate::services::storage_scope(tenant).unwrap(),
                category,
                0,
                1,
            )
            .await
            .unwrap();
            UserStatsService::adjust_reply_count_in_tx(&txn, tenant, Some(reply_author), 1)
                .await
                .unwrap();
        }
        let mut active: forum_topic::ActiveModel = TopicService::find_topic_in_tx(
            &txn,
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
        )
        .await
        .unwrap()
        .into();
        active.status = Set(status);
        active.is_locked = Set(status == TopicStatus::Archived);
        let topic = active.update(&txn).await.unwrap();
        reconcile_finalized_import_topic_aggregates_in_tx(
            &txn,
            crate::services::storage_scope(tenant).unwrap(),
            &topic,
        )
        .await
        .unwrap();
        txn.commit().await.unwrap();

        let counted = if status == TopicStatus::Archived {
            0
        } else {
            1
        };
        let category_row = forum_category::Entity::find_by_id(category)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (category_row.topic_count, category_row.reply_count),
            (1 + counted, 1 + counted),
            "{status}"
        );
        let topic_row = forum_topic::Entity::find_by_id(topic_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(topic_row.reply_count, 1, "{status}");
        let topic_stats = forum_user_stat::Entity::find_by_id((tenant, topic_author))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let reply_stats = forum_user_stat::Entity::find_by_id((tenant, reply_author))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (topic_stats.topic_count, topic_stats.reply_count),
            (counted, 0),
            "{status}"
        );
        assert_eq!(
            (reply_stats.topic_count, reply_stats.reply_count),
            (1, 1 + counted),
            "{status}"
        );
    }
}
