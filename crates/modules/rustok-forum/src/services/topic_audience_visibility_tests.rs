//! Transaction-local inherited anonymous floor, independent of Taxonomy storage.
use super::*;
use crate::entities::*;
use rustok_api::{Permission, PortActor};
use rustok_core::UserRole;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, Database, DatabaseBackend, Schema, Statement,
    TransactionTrait,
};
use std::sync::Arc;
use std::time::Duration;

use crate::services::test_taxonomy_reads::TestTaxonomy;

async fn fixture(port: &TestTaxonomy) -> (DatabaseConnection, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let schema = Schema::new(DatabaseBackend::Sqlite);
    macro_rules! table {
        ($module:ident) => {
            db.execute_raw(
                DatabaseBackend::Sqlite.build(&schema.create_table_from_entity($module::Entity)),
            )
            .await
            .unwrap();
        };
    }
    let mut category_table = schema.create_table_from_entity(forum_category::Entity);
    category_table.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(sea_orm::DbBackend::Sqlite.build(&category_table))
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
    table!(forum_category_audience_policy);
    table!(forum_category_audience_role);
    table!(forum_category_audience_channel);
    table!(forum_category_audience_group);
    table!(forum_category_audience_user);
    table!(forum_topic);
    // The owner facade omits the physical tombstone column from its entity.
    db.execute_unprepared("ALTER TABLE forum_topics ADD COLUMN deleted_at TEXT NULL")
        .await
        .unwrap();
    table!(forum_topic_audience_policy);
    table!(forum_topic_audience_role);
    table!(forum_topic_audience_channel);
    table!(forum_topic_audience_group);
    table!(forum_topic_audience_user);
    for id in [port.parent, port.category] {
        let category_tx = db.begin().await.unwrap();
        rustok_api::StorageScope::try_from(port.tenant)
            .expect("fixture storage")
            .insert_on::<forum_category::Entity>(
                &category_tx,
                [forum_category::Model {
                    id: id,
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
    }
    let topic = Uuid::new_v4();
    forum_topic::ActiveModel {
        id: Set(topic),
        tenant_id: Set(port.tenant),
        category_id: Set(port.category),
        author_id: Set(None),
        status: Set(TopicStatus::Open),
        metadata: Set(serde_json::json!({})),
        is_pinned: Set(false),
        is_locked: Set(false),
        reply_count: Set(0),
        last_reply_at: Set(None),
        created_at: Set(chrono::Utc::now().into()),
        updated_at: Set(chrono::Utc::now().into()),
    }
    .insert(&db)
    .await
    .unwrap();
    (db, topic)
}

#[tokio::test]
async fn anonymous_owner_floor_reads_uncommitted_ancestor_policy_and_rolls_back() {
    let mut port = TestTaxonomy::new();
    port.require_transaction = true;
    let (db, topic) = fixture(&port).await;
    let visibility = ForumTopicAudienceVisibilityService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let viewer = ForumTopicAudienceViewer::public();
    let txn = db.begin().await.unwrap();
    assert!(
        visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic,
                &viewer
            )
            .await
            .unwrap()
    );
    // The restriction exists only in this transaction. A pool fallback either
    // loses it or blocks on the fixture's single SQLite connection.
    rustok_api::StorageScope::try_from(port.tenant)
        .unwrap()
        .insert_on::<forum_category_policy::Entity>(
            &txn,
            [forum_category_policy::Model {
                category_id: port.parent,
                allows_topics: true,
                visibility_override: Some(crate::ForumCategoryVisibility::Authenticated),
                updated_at: chrono::Utc::now().into(),
            }],
        )
        .await
        .unwrap();
    assert!(
        !visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic,
                &viewer
            )
            .await
            .unwrap()
    );
    txn.rollback().await.unwrap();
    let txn = db.begin().await.unwrap();
    assert!(
        visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic,
                &viewer
            )
            .await
            .unwrap()
    );
    txn.rollback().await.unwrap();
    assert!(!port.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn anonymous_owner_transaction_propagates_selected_provider_failure() {
    let mut port = TestTaxonomy::new();
    port.require_transaction = true;
    port.fail_at = Some("parents");
    let (db, topic) = fixture(&port).await;
    let visibility = ForumTopicAudienceVisibilityService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic,
                &ForumTopicAudienceViewer::public()
            )
            .await,
        Err(ForumError::CapabilityFailure { .. })
    ));
    txn.rollback().await.unwrap();
    assert_eq!(port.calls.lock().unwrap().as_slice(), &["parents"]);
}

#[tokio::test]
async fn owner_visibility_hides_archived_topics_from_non_authors_and_keeps_author_access() {
    let port = TestTaxonomy::new();
    let (db, topic_id) = fixture(&port).await;
    let author_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE forum_topics SET status = ?1, author_id = ?2 WHERE tenant_id = ?3 AND id = ?4",
        vec![
            TopicStatus::Archived.to_string().into(),
            author_id.into(),
            port.tenant.into(),
            topic_id.into(),
        ],
    ))
    .await
    .unwrap();

    let visibility = ForumTopicAudienceVisibilityService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let make_viewer = |user_id: Uuid| {
        ForumTopicAudienceViewer::authenticated(
            SecurityContext::from_permissions(
                UserRole::Customer,
                Some(user_id),
                [Permission::FORUM_TOPICS_READ],
            ),
            PortContext::new(
                port.tenant.to_string(),
                PortActor::user(user_id.to_string()),
                "en",
                "forum-archived-owner-visibility",
            )
            .with_deadline(Duration::from_secs(1)),
        )
        .expect("authenticated viewer context should match")
    };

    let outsider = make_viewer(Uuid::new_v4());
    assert!(
        !visibility
            .is_topic_owner_visible(
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic_id,
                &outsider
            )
            .await
            .unwrap(),
        "an approved reply's parent archive must not pass the shared owner visibility gate"
    );
    let author = make_viewer(author_id);
    assert!(
        visibility
            .is_topic_owner_visible(
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic_id,
                &author
            )
            .await
            .unwrap(),
        "the topic author retains owner access to archived content"
    );

    let txn = db.begin().await.unwrap();
    assert!(
        !visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic_id,
                &outsider
            )
            .await
            .unwrap(),
        "transactional write gates must apply the same archived-topic rule"
    );
    assert!(
        visibility
            .is_topic_owner_visible_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                topic_id,
                &author
            )
            .await
            .unwrap(),
        "transactional owner access must preserve the author's archive access"
    );
    txn.rollback().await.unwrap();
}

#[tokio::test]
async fn exact_topic_read_admission_is_bound_to_original_storage_scope() {
    let port = TestTaxonomy::new();
    let (db, topic) = fixture(&port).await;
    let storage = StorageScope::try_from(port.tenant).unwrap();
    let foreign = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let user = Uuid::new_v4();
    let viewer = ForumTopicAudienceViewer::authenticated(
        SecurityContext::from_permission_snapshot(Some(user), &[Permission::FORUM_TOPICS_READ]),
        storage.port_context(
            PortActor::user(user.to_string()),
            "en",
            "exact-topic-storage",
        ),
    )
    .unwrap();
    let visibility = ForumTopicAudienceVisibilityService::new(db, None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let admission = visibility
        .admit_exact_read(storage, topic, None, &viewer)
        .await
        .unwrap()
        .expect("exact owner admission");
    assert!(
        visibility
            .exact_read_still_current(storage, &admission, None, &viewer)
            .await
            .unwrap()
    );
    port.calls.lock().unwrap().clear();
    assert!(
        !visibility
            .exact_read_still_current(foreign, &admission, None, &viewer)
            .await
            .unwrap()
    );
    assert!(
        port.calls.lock().unwrap().is_empty(),
        "foreign binding cannot read selected owner policy"
    );
}
