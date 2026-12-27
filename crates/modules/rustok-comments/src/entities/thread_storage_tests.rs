use rustok_api::StorageScope;
use sea_orm::{
    ColumnTrait, ConnectionTrait, Database, DatabaseConnection, PaginatorTrait, QueryFilter,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use super::{comment_thread, comment_thread_identity_lock};

async fn setup() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let manager = SchemaManager::new(&db);
    for migration in crate::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    db
}

#[tokio::test]
async fn canonical_thread_reuses_only_the_bound_identity() {
    let db = setup().await;
    let first = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let second = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let target = Uuid::new_v4();

    let txn = db.begin().await.unwrap();
    // Mimic the retained identity row after a previously deleted thread.
    first
        .upsert_on::<comment_thread_identity_lock::Entity>(
            &txn,
            comment_thread_identity_lock::Model {
                target_type: "blog_post".into(),
                target_id: target,
                created_at: chrono::Utc::now().fixed_offset(),
            },
            &[],
        )
        .await
        .unwrap();
    let a = comment_thread::find_or_create_in_tx(&txn, first, "blog_post", target)
        .await
        .unwrap();
    let b = comment_thread::find_or_create_in_tx(&txn, second, "blog_post", target)
        .await
        .unwrap();
    txn.commit().await.unwrap();
    assert_ne!(a.id, b.id);

    let txn = db.begin().await.unwrap();
    let replay = comment_thread::find_or_create_in_tx(&txn, first, "blog_post", target)
        .await
        .unwrap();
    let different_kind = comment_thread::find_or_create_in_tx(&txn, first, "catalog_item", target)
        .await
        .unwrap();
    txn.commit().await.unwrap();
    assert_eq!(a.id, replay.id);
    assert_ne!(a.id, different_kind.id);
}

#[tokio::test]
async fn thread_insert_error_aborts_the_identity_reservation() {
    let db = setup().await;
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let target = Uuid::new_v4();
    db.execute_unprepared(
        "CREATE TRIGGER fail_thread_insert BEFORE INSERT ON comment_threads
         BEGIN SELECT RAISE(ABORT, 'fixture thread insert failed'); END",
    )
    .await
    .unwrap();

    let txn = db.begin().await.unwrap();
    let error = comment_thread::find_or_create_in_tx(&txn, storage, "blog_post", target)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("fixture thread insert failed"));
    txn.rollback().await.unwrap();
    assert_eq!(
        storage
            .rows::<comment_thread_identity_lock::Entity>()
            .filter(comment_thread_identity_lock::Column::TargetId.eq(target))
            .count(&db)
            .await
            .unwrap(),
        0
    );

    db.execute_unprepared("DROP TRIGGER fail_thread_insert")
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    comment_thread::find_or_create_in_tx(&txn, storage, "blog_post", target)
        .await
        .unwrap();
    txn.commit().await.unwrap();
}
