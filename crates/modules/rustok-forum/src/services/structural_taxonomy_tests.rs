//! Forum-only transaction regressions: selected hierarchy, lifecycle and deletion disclosure.
//! No concrete Taxonomy tables or provider fallback are available to these tests.
use crate::ForumError;
use crate::entities::*;
use rustok_api::Permission;
use rustok_core::SecurityContext;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    EntityTrait, PaginatorTrait, Schema, Statement, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

use super::test_audience_schema as audience_schema;
use super::test_taxonomy_reads::TestTaxonomy;

async fn fixture() -> (DatabaseConnection, TestTaxonomy, forum_topic::Model) {
    let (db, tenant, category, topic) = audience_schema::fixture().await;
    let schema = Schema::new(DatabaseBackend::Sqlite);
    macro_rules! table {
        ($entity:ident) => {
            db.execute_raw(
                DatabaseBackend::Sqlite.build(&schema.create_table_from_entity($entity::Entity)),
            )
            .await
            .unwrap();
        };
    }
    let mut lifecycle_table = schema.create_table_from_entity(forum_category_lifecycle::Entity);
    lifecycle_table.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(DatabaseBackend::Sqlite.build(&lifecycle_table))
        .await
        .unwrap();
    let mut policy_table = schema.create_table_from_entity(forum_category_policy::Entity);
    policy_table.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(DatabaseBackend::Sqlite.build(&policy_table))
        .await
        .unwrap();
    table!(forum_topic_channel_access);
    table!(forum_reply);
    let mut bound = schema.create_table_from_entity(forum_solution::Entity);
    bound.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(DatabaseBackend::Sqlite.build(&bound))
        .await
        .unwrap();
    let mut bound = schema.create_table_from_entity(forum_topic_move_operation::Entity);
    bound.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(DatabaseBackend::Sqlite.build(&bound))
        .await
        .unwrap();
    table!(forum_topic_merge_operation);
    let mut bound = schema.create_table_from_entity(forum_domain_event::Entity);
    bound.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(DatabaseBackend::Sqlite.build(&bound))
        .await
        .unwrap();
    db.execute_unprepared("ALTER TABLE forum_topics ADD COLUMN deleted_at TEXT NULL")
        .await
        .unwrap();
    db.execute_unprepared("CREATE TABLE forum_topic_move_locks (tenant_id BLOB PRIMARY KEY, touched_at TEXT NOT NULL);
        CREATE TABLE forum_topic_merge_locks (tenant_id BLOB PRIMARY KEY, touched_at TEXT NOT NULL);
        CREATE TABLE forum_topic_solution_locks (tenant_id BLOB, topic_id BLOB, touched_at TEXT NOT NULL, PRIMARY KEY (tenant_id, topic_id));
        CREATE UNIQUE INDEX fixture_forum_topics_identity ON forum_topics (tenant_id, id);
        CREATE TABLE observed_topic_writes (topic_id BLOB);
        CREATE TRIGGER observe_topic_writes AFTER UPDATE ON forum_topics BEGIN INSERT INTO observed_topic_writes VALUES (NEW.id); END;")
        .await.unwrap();
    // Use both real snapshot migrations: disclosure is generation-bound and
    // append-only, not the former single-row test approximation.
    let schema_manager = SchemaManager::new(&db);
    for name in [
        "m20260806_000025_add_forum_topic_route_tombstone_visibility",
        "m20261209_000049_version_forum_route_delete_visibility",
    ] {
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .expect("Forum snapshot owner migration should be registered");
        migration.up(&schema_manager).await.unwrap();
    }
    let mut port = TestTaxonomy::new();
    port.tenant = tenant;
    port.category = category;
    port.require_transaction = true;
    let category_tx = db.begin().await.unwrap();
    rustok_api::StorageScope::try_from(tenant)
        .expect("fixture storage")
        .insert_on::<forum_category::Entity>(
            &category_tx,
            [forum_category::Model {
                id: port.parent,
                moderated: false,
                topic_count: 0,
                reply_count: 0,
                created_at: chrono::Utc::now().into(),
                updated_at: chrono::Utc::now().into(),
            }],
        )
        .await
        .unwrap();
    category_tx.commit().await.unwrap();
    let topic = forum_topic::Entity::find_by_id(topic)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    (db, port, topic)
}

async fn archive_parent(txn: &sea_orm::DatabaseTransaction, port: &TestTaxonomy) {
    rustok_api::StorageScope::try_from(port.tenant)
        .unwrap()
        .insert_on::<forum_category_lifecycle::Entity>(
            txn,
            [forum_category_lifecycle::Model {
                category_id: port.parent,
                archived_at: chrono::Utc::now().into(),
                updated_at: chrono::Utc::now().into(),
            }],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn lifecycle_uses_selected_ancestor_and_uncommitted_state_then_recovers_after_rollback() {
    let (db, port, _) = fixture().await;
    let txn = db.begin().await.unwrap();
    archive_parent(&txn, &port).await;
    assert!(matches!(
        super::category_lifecycle::ensure_category_tree_target_is_active_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            port.category
        )
        .await,
        Err(ForumError::Validation(_))
    ));
    assert!(matches!(
        super::category_lifecycle::ensure_category_restore_target_is_active_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            port.category
        )
        .await,
        Err(ForumError::Validation(_))
    ));
    txn.rollback().await.unwrap();
    let txn = db.begin().await.unwrap();
    super::category_lifecycle::ensure_category_tree_target_is_active_in_tx(
        &port,
        &txn,
        crate::services::storage_scope(port.tenant).unwrap(),
        port.category,
    )
    .await
    .unwrap();
    txn.rollback().await.unwrap();
    assert_eq!(*port.calls.lock().unwrap(), vec!["parents"; 3]);
}

#[tokio::test]
async fn lifecycle_rejects_incomplete_projection_and_preserves_typed_provider_error() {
    let (db, mut port, _) = fixture().await;
    port.parent_projection = Some(HashMap::from([(port.category, None)]));
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        super::category_lifecycle::ensure_category_tree_target_is_active_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            port.category
        )
        .await,
        Err(ForumError::Validation(_))
    ));
    txn.rollback().await.unwrap();
    port.parent_projection = None;
    port.calls.lock().unwrap().clear();
    port.fail_at = Some("parents");
    let txn = db.begin().await.unwrap();
    let error = super::category_lifecycle::ensure_category_restore_target_is_active_in_tx(
        &port,
        &txn,
        crate::services::storage_scope(port.tenant).unwrap(),
        port.category,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        ForumError::CapabilityFailure {
            retryable: true,
            ..
        }
    ));
    txn.rollback().await.unwrap();
}

fn manager() -> SecurityContext {
    SecurityContext::from_permission_snapshot(
        Some(Uuid::new_v4()),
        &[Permission::FORUM_TOPICS_MANAGE],
    )
}

fn bus(db: &DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())))
}

async fn assert_no_command_writes(db: &DatabaseConnection) {
    assert_eq!(
        forum_topic_move_operation::Entity::find()
            .count(db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        forum_topic_merge_operation::Entity::find()
            .count(db)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        forum_domain_event::Entity::find().count(db).await.unwrap(),
        0
    );
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS writes FROM observed_topic_writes",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "writes").unwrap(), 0);
}

#[tokio::test]
async fn move_rolls_back_placement_when_selected_post_write_policy_fails() {
    let (db, mut port, topic) = fixture().await;
    // Two lifecycle reads, target category policy, then post-write topic policy.
    port.fail_at = Some("parents");
    port.fail_on_call = 4;
    let result = super::topic_move::ForumTopicMoveService::new(
        db.clone(),
        bus(&db),
        rustok_api::StorageScope::try_from(port.tenant).unwrap(),
    )
    .with_taxonomy_port(Arc::new(port.clone()))
    .move_topic(
        topic.id,
        manager(),
        super::topic_move::MoveForumTopicInput {
            operation_id: Uuid::new_v4(),
            target_category_id: port.parent,
            reason: "provider rollback".into(),
        },
    )
    .await;
    assert!(
        matches!(
            result,
            Err(ForumError::CapabilityFailure {
                retryable: true,
                ..
            })
        ),
        "expected selected provider failure, got {result:?}"
    );
    assert_eq!(*port.calls.lock().unwrap(), vec!["parents"; 4]);
    assert_eq!(
        forum_topic::Entity::find_by_id(topic.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        topic
    );
    assert_no_command_writes(&db).await;
}

#[tokio::test]
async fn merge_rolls_back_target_when_selected_post_write_policy_fails() {
    let (db, mut port, source) = fixture().await;
    // The owner merge allocates after the persisted reply-position watermark.
    // Its migrations own both initial and moved-position advancement.
    let schema_manager = SchemaManager::new(&db);
    for name in [
        "m20260713_000010_harden_forum_wave_invariants",
        "m20260804_000023_advance_forum_reply_range_move_positions",
    ] {
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .expect("Forum position owner migration should be registered");
        migration.up(&schema_manager).await.unwrap();
    }
    let reply = forum_reply::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(port.tenant),
        topic_id: Set(source.id),
        author_id: Set(None),
        parent_reply_id: Set(None),
        status: Set(crate::ReplyStatus::Approved),
        position: Set(1),
        created_at: Set(chrono::Utc::now().into()),
        updated_at: Set(chrono::Utc::now().into()),
    }
    .insert(&db)
    .await
    .unwrap();
    let mut source_active: forum_topic::ActiveModel = source.into();
    source_active.reply_count = Set(1);
    let source = source_active.update(&db).await.unwrap();
    let mut target: forum_topic::ActiveModel = source.clone().into();
    target.id = Set(Uuid::new_v4());
    target.category_id = Set(port.parent);
    target.reply_count = Set(0);
    let target = target.insert(&db).await.unwrap();
    db.execute_unprepared("DELETE FROM observed_topic_writes")
        .await
        .unwrap();
    // Cross-category merge is valid; it must consult the target policy, not demand equality.
    port.fail_at = Some("parents");
    port.fail_on_call = 3;
    let result = super::topic_merge::ForumTopicMergeService::new(
        db.clone(),
        bus(&db),
        rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
    )
    .with_taxonomy_port(Arc::new(port.clone()))
    .merge_topic(
        target.id,
        manager(),
        super::topic_merge::MergeForumTopicInput {
            operation_id: Uuid::new_v4(),
            source_topic_id: source.id,
            reason: "provider rollback".into(),
        },
    )
    .await;
    assert!(
        matches!(
            result,
            Err(ForumError::CapabilityFailure {
                retryable: true,
                ..
            })
        ),
        "expected the selected post-write policy failure, got {result:?}"
    );
    assert_eq!(*port.calls.lock().unwrap(), vec!["parents"; 3]);
    assert_eq!(
        forum_topic::Entity::find_by_id(source.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        source
    );
    assert_eq!(
        forum_topic::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        target
    );
    assert_eq!(
        forum_reply::Entity::find_by_id(reply.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        reply
    );
    assert_no_command_writes(&db).await;
}

use super::topic_owner::route_tombstone_visibility::ForumTopicRouteTombstoneVisibilityService as Tombstones;

#[tokio::test]
async fn tombstone_snapshot_reads_selected_base_and_richer_ancestor_in_writer_transaction() {
    for base_floor in [true, false] {
        let (db, port, topic) = fixture().await;
        let txn = db.begin().await.unwrap();
        if base_floor {
            rustok_api::StorageScope::try_from(port.tenant)
                .unwrap()
                .insert_on::<forum_category_policy::Entity>(
                    &txn,
                    [forum_category_policy::Model {
                        category_id: port.parent,
                        allows_topics: true,
                        visibility_override: Some(
                            crate::visibility::ForumCategoryVisibility::Authenticated,
                        ),
                        updated_at: chrono::Utc::now().into(),
                    }],
                )
                .await
                .unwrap();
        } else {
            forum_category_audience_policy::ActiveModel {
                tenant_id: Set(port.tenant),
                category_id: Set(port.parent),
                minimum_trust_level: Set(Some(1)),
                updated_at: Set(chrono::Utc::now().into()),
            }
            .insert(&txn)
            .await
            .unwrap();
        }
        Tombstones::record_locked_delete_snapshot_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            &topic,
        )
        .await
        .unwrap();
        let row = txn
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT publicly_disclosable FROM forum_topic_route_tombstone_visibility",
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(!row.try_get::<bool>("", "publicly_disclosable").unwrap());
        assert_eq!(
            *port.calls.lock().unwrap(),
            vec!["parents"; if base_floor { 1 } else { 2 }]
        );
        txn.rollback().await.unwrap();
        assert!(
            !Tombstones::new(db.clone())
                .can_disclose_public_gone(
                    crate::services::storage_scope(port.tenant).unwrap(),
                    topic.id,
                    None,
                )
                .await
                .unwrap()
        );
        // The rolled-back private policy/snapshot must not contaminate the next attempt.
        let txn = db.begin().await.unwrap();
        Tombstones::record_locked_delete_snapshot_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            &topic,
        )
        .await
        .unwrap();
        // The lifecycle owner marks deletion in the same transaction.
        // A snapshot alone must never authorize a public Gone response.
        let marked = txn
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE forum_topics SET deleted_at = CURRENT_TIMESTAMP WHERE tenant_id = ? AND id = ?",
                [port.tenant.into(), topic.id.into()],
            ))
            .await
            .unwrap();
        assert_eq!(marked.rows_affected(), 1);
        txn.commit().await.unwrap();
        assert!(
            Tombstones::new(db)
                .can_disclose_public_gone(
                    crate::services::storage_scope(port.tenant).unwrap(),
                    topic.id,
                    None,
                )
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn tombstone_provider_failure_never_publishes_a_disclosable_snapshot() {
    for fail_on_call in [1, 2] {
        let (db, mut port, topic) = fixture().await;
        port.fail_at = Some("parents");
        port.fail_on_call = fail_on_call;
        let txn = db.begin().await.unwrap();
        let result = Tombstones::record_locked_delete_snapshot_in_tx(
            &port,
            &txn,
            crate::services::storage_scope(port.tenant).unwrap(),
            &topic,
        )
        .await;
        assert!(matches!(
            result,
            Err(ForumError::CapabilityFailure {
                retryable: true,
                ..
            })
        ));
        txn.rollback().await.unwrap();
        assert!(
            !Tombstones::new(db)
                .can_disclose_public_gone(
                    crate::services::storage_scope(port.tenant).unwrap(),
                    topic.id,
                    None,
                )
                .await
                .unwrap()
        );
    }
}
