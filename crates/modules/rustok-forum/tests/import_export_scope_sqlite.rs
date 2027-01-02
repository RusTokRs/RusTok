use std::sync::Arc;

use rustok_api::{RichTextDocument, StorageScope};
use rustok_core::{MigrationSource, SecurityContext};
use rustok_forum::mentions::ForumContentTarget;
use rustok_forum::{
    CategoryService, ForumImportEntityKind, ForumImportExternalRef, ForumImportRelationEventMode,
    ForumImportRelationMode, ForumImportReplyTombstoneFact, ForumImportTombstonePreparationRequest,
    ForumImportTombstonePreparer, ForumImportWriteEventMode, ForumModule,
    ForumPreparedImportCategory, ForumPreparedImportContentRelations,
    ForumPreparedImportRelationBatch, ForumPreparedImportReply, ForumPreparedImportTopic,
    ForumPreparedImportWriteBatch, ReplyService, ReplyStatus, TopicService, TopicStatus,
    export_mapping::{
        ForumExportPageComposer, ForumExportReadTargetKind, ForumExportSourceInventoryRequest,
        ForumExportSourceInventoryService,
    },
    services::ForumImportWriteService,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TransactionalEventBus) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL)")
        .await
        .unwrap();
    let schema = SchemaManager::new(&db);
    for migration in OutboxModule
        .migrations()
        .into_iter()
        .chain(TaxonomyModule.migrations())
    {
        migration.up(&schema).await.unwrap();
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .unwrap();
    for migration in ForumModule.migrations() {
        migration.up(&schema).await.unwrap();
    }
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, bus)
}

fn source(kind: ForumImportEntityKind, key: &str) -> ForumImportExternalRef {
    ForumImportExternalRef {
        source: "nodebb".into(),
        kind,
        key: format!(
            "{}:{key}",
            match kind {
                ForumImportEntityKind::Category => "category",
                ForumImportEntityKind::Topic => "topic",
                ForumImportEntityKind::Post => "post",
                ForumImportEntityKind::User => "user",
            }
        ),
    }
}

fn relation(
    source: ForumImportExternalRef,
    target: ForumContentTarget,
) -> ForumPreparedImportContentRelations {
    ForumPreparedImportContentRelations {
        source,
        target,
        locale: "en".into(),
        mode: ForumImportRelationMode::SuppressRelations,
        mentions: vec![],
        audiences: vec![],
        quotes: vec![],
    }
}

#[tokio::test]
async fn import_and_export_share_admitted_binding_and_selected_taxonomy() {
    let (db, bus) = setup().await;
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let foreign = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let admin = SecurityContext::system();
    let category_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    let deleted_id = Uuid::new_v4();
    let category_source = source(ForumImportEntityKind::Category, "1");
    let topic_source = source(ForumImportEntityKind::Topic, "2");
    let body_source = source(ForumImportEntityKind::Post, "3");
    let reply_source = source(ForumImportEntityKind::Post, "4");
    let deleted_source = source(ForumImportEntityKind::Post, "5");
    let timestamp = 1_700_000_000_000;
    let make_reply = |id, source, status| ForumPreparedImportReply {
        source,
        id,
        topic_id,
        author: None,
        locale: "en".into(),
        content: RichTextDocument::single_paragraph("Imported answer"),
        status,
        parent_reply_id: None,
        created_at_ms: timestamp,
    };
    let relations = ForumPreparedImportRelationBatch {
        writes: ForumPreparedImportWriteBatch {
            storage,
            locale: "en".into(),
            event_mode: ForumImportWriteEventMode::SuppressInteractiveEvents,
            categories: vec![ForumPreparedImportCategory {
                source: category_source,
                id: category_id,
                parent_id: None,
                locale: "en".into(),
                name: "Imported category".into(),
                slug: "imported-category".into(),
                description: None,
                position: 0,
                moderated: false,
                icon: None,
                color: None,
                created_at_ms: timestamp,
            }],
            topics: vec![ForumPreparedImportTopic {
                source: topic_source.clone(),
                id: topic_id,
                category_id,
                author: None,
                locale: "en".into(),
                title: "Imported topic".into(),
                slug: Some("imported-topic".into()),
                body_source,
                body: RichTextDocument::single_paragraph("Imported body"),
                status: TopicStatus::Open,
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
                is_pinned: false,
                is_locked: false,
                created_at_ms: timestamp,
            }],
            replies: vec![
                make_reply(reply_id, reply_source.clone(), ReplyStatus::Approved),
                make_reply(deleted_id, deleted_source.clone(), ReplyStatus::Deleted),
            ],
        },
        relation_event_mode: ForumImportRelationEventMode::SuppressAddedTargetEvents,
        topics: vec![relation(topic_source, ForumContentTarget::topic(topic_id))],
        replies: vec![
            relation(reply_source, ForumContentTarget::reply(reply_id)),
            relation(
                deleted_source.clone(),
                ForumContentTarget::reply(deleted_id),
            ),
        ],
    };
    let batch = ForumImportTombstonePreparer
        .prepare(ForumImportTombstonePreparationRequest {
            relations,
            deleted_replies: vec![ForumImportReplyTombstoneFact {
                source: deleted_source,
                deleted_at_ms: timestamp + 1000,
            }],
        })
        .unwrap();
    let inventory = ForumExportSourceInventoryService::new(db.clone());
    let inventory_request = |storage, kind| ForumExportSourceInventoryRequest {
        storage,
        kind,
        after_id: None,
        limit: 16,
    };
    let request = inventory_request(storage, ForumExportReadTargetKind::Category);
    let missing = ForumImportWriteService::new(db.clone(), bus.clone());
    assert!(
        missing
            .apply_prepared_batch(storage, &admin, &batch)
            .await
            .is_err()
    );
    assert!(
        inventory
            .list_page(&admin, &request)
            .await
            .unwrap()
            .ids
            .is_empty()
    );

    let taxonomy = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
    let writer = missing.with_taxonomy_port(taxonomy.clone());
    assert!(
        writer
            .apply_prepared_batch(foreign, &admin, &batch)
            .await
            .is_err()
    );
    let mut missing_proof = batch.clone();
    missing_proof.deleted_replies.clear();
    assert!(
        writer
            .apply_prepared_batch(storage, &admin, &missing_proof)
            .await
            .is_err()
    );
    assert!(
        inventory
            .list_page(&admin, &request)
            .await
            .unwrap()
            .ids
            .is_empty()
    );
    let result = writer
        .apply_prepared_batch(storage, &admin, &batch)
        .await
        .unwrap();
    assert_eq!(result.storage, storage);
    assert_eq!(result.category_ids, vec![category_id]);
    assert_eq!(result.topic_ids, vec![topic_id]);
    assert_eq!(result.reply_ids, vec![reply_id, deleted_id]);
    let tombstone = db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "SELECT status, deleted_at, updated_at FROM forum_replies WHERE tenant_id = ? AND id = ?",
        [storage.for_adapter().into(), deleted_id.into()],
    )).await.unwrap().unwrap();
    assert_eq!(
        tombstone.try_get::<String>("", "status").unwrap(),
        "deleted"
    );
    for column in ["deleted_at", "updated_at"] {
        assert_eq!(
            tombstone
                .try_get::<chrono::DateTime<chrono::FixedOffset>>("", column)
                .unwrap()
                .timestamp_millis(),
            timestamp + 1000
        );
    }
    let revisions = db.query_all_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "SELECT created_at FROM forum_reply_revisions WHERE tenant_id = ? AND reply_id = ? AND revision_reason = 'delete'",
        [storage.for_adapter().into(), deleted_id.into()],
    )).await.unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(
        revisions[0]
            .try_get::<chrono::DateTime<chrono::FixedOffset>>("", "created_at")
            .unwrap()
            .timestamp_millis(),
        timestamp + 1000
    );
    let topic = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT reply_count FROM forum_topics WHERE tenant_id = ? AND id = ?",
            [storage.for_adapter().into(), topic_id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(topic.try_get::<i32>("", "reply_count").unwrap(), 1);

    assert!(
        writer
            .apply_prepared_batch(storage, &admin, &batch)
            .await
            .is_err()
    );

    let categories = CategoryService::new(db.clone()).with_taxonomy_port(taxonomy.clone());
    let topics = TopicService::new(db.clone(), bus.clone()).with_taxonomy_port(taxonomy.clone());
    let replies = ReplyService::new(db.clone(), bus).with_taxonomy_port(taxonomy);
    for (kind, id) in [
        (ForumExportReadTargetKind::Category, category_id),
        (ForumExportReadTargetKind::Topic, topic_id),
        (ForumExportReadTargetKind::Reply, reply_id),
    ] {
        let page = ForumExportPageComposer
            .compose_page(
                &inventory,
                &categories,
                &topics,
                &replies,
                &admin,
                &inventory_request(storage, kind),
            )
            .await
            .unwrap();
        assert_eq!(page.source.storage, storage);
        let mut expected_ids = vec![id];
        if kind == ForumExportReadTargetKind::Reply {
            expected_ids.push(deleted_id);
            expected_ids.sort();
        }
        assert_eq!(page.source.ids, expected_ids);
        let fragment = page.fragment.unwrap();
        assert_eq!(fragment.tenant_id, storage.for_adapter());
        match kind {
            ForumExportReadTargetKind::Category => {
                assert_eq!(fragment.categories[0].name, "Imported category")
            }
            ForumExportReadTargetKind::Topic => {
                assert_eq!(fragment.topics[0].title, "Imported topic")
            }
            ForumExportReadTargetKind::Reply => {
                assert_eq!(fragment.replies.len(), 2);
                assert!(
                    fragment
                        .replies
                        .iter()
                        .any(|reply| reply.id == reply_id && reply.status == "approved")
                );
                assert!(
                    fragment
                        .replies
                        .iter()
                        .any(|reply| reply.id == deleted_id && reply.status == "deleted")
                );
            }
        }
        let foreign_page = inventory
            .list_page(&admin, &inventory_request(foreign, kind))
            .await
            .unwrap();
        assert!(foreign_page.ids.is_empty());
    }
}
