//! `require_in_tx` must enforce denial itself, not return an unchecked preview.
use crate::entities::*;
use crate::{
    ForumError, ForumReplyCreateAudienceAuthorizationService,
    ForumTopicCreateAudienceAuthorizationService,
};
use rustok_api::{Permission, PortActor, PortContext};
use rustok_core::SecurityContext;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, Statement, TransactionTrait,
};
use std::sync::Arc;
use uuid::Uuid;

use super::test_audience_schema as audience_schema;
use super::test_taxonomy_reads::TestTaxonomy;

async fn fixture() -> (DatabaseConnection, TestTaxonomy, forum_topic::Model) {
    let (db, tenant, category, topic_id) = audience_schema::fixture().await;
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
    let topic = forum_topic::Entity::find_by_id(topic_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    (db, port, topic)
}

fn security(user: Uuid) -> SecurityContext {
    SecurityContext::from_permission_snapshot(
        Some(user),
        &[
            Permission::FORUM_TOPICS_CREATE,
            Permission::FORUM_REPLIES_CREATE,
        ],
    )
}

#[tokio::test]
async fn transactional_require_enforces_ancestor_denial_and_recovers_after_rollback() {
    let (db, port, topic) = fixture().await;
    let user = Uuid::new_v4();
    let topics = ForumTopicCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let replies = ForumReplyCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let txn = db.begin().await.unwrap();
    for prefix in [
        "forum_category_topic_create_audience",
        "forum_category_reply_create_audience",
    ] {
        txn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Sqlite,
            format!("INSERT INTO {prefix}_policies (tenant_id, category_id, minimum_trust_level, updated_at) VALUES ($1, $2, NULL, CURRENT_TIMESTAMP)"),
            [port.tenant.into(), port.parent.into()])).await.unwrap();
        txn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Sqlite,
            format!("INSERT INTO {prefix}_users (tenant_id, category_id, user_id, effect) VALUES ($1, $2, $3, 'deny')"),
            [port.tenant.into(), port.parent.into(), user.into()])).await.unwrap();
    }
    assert!(
        matches!(topics.require_in_tx(&txn, rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"), port.category, &security(user), None).await,
        Err(ForumError::Forbidden(message)) if message == "Forum topic creation is unavailable for the current audience")
    );
    assert!(
        matches!(replies.require_in_tx(&txn, rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"), &topic, &security(user), None).await,
        Err(ForumError::Forbidden(message)) if message == "Forum reply creation is unavailable for the current audience")
    );
    txn.rollback().await.unwrap();
    let txn = db.begin().await.unwrap();
    assert!(
        topics
            .require_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                port.category,
                &security(user),
                None
            )
            .await
            .unwrap()
            .allowed
    );
    assert!(
        replies
            .require_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                &topic,
                &security(user),
                None
            )
            .await
            .unwrap()
            .allowed
    );
    txn.rollback().await.unwrap();
}

#[tokio::test]
async fn transactional_require_enforces_topic_local_reply_denial_without_blocking_topic_creation() {
    let (db, port, topic) = fixture().await;
    let user = Uuid::new_v4();
    let txn = db.begin().await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Sqlite,
        "INSERT INTO forum_topic_reply_create_audience_policies (tenant_id, topic_id, minimum_trust_level, updated_at) VALUES ($1, $2, NULL, CURRENT_TIMESTAMP)",
        [port.tenant.into(), topic.id.into()])).await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Sqlite,
        "INSERT INTO forum_topic_reply_create_audience_users (tenant_id, topic_id, user_id, effect) VALUES ($1, $2, $3, 'deny')",
        [port.tenant.into(), topic.id.into(), user.into()])).await.unwrap();
    let replies = ForumReplyCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    assert!(
        matches!(replies.require_in_tx(&txn, rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"), &topic, &security(user), None).await,
        Err(ForumError::Forbidden(message)) if message == "Forum reply creation is unavailable for the current audience")
    );
    let topics = ForumTopicCreateAudienceAuthorizationService::new(db, None)
        .with_taxonomy_port(Arc::new(port.clone()));
    assert!(
        topics
            .require_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                port.category,
                &security(user),
                None
            )
            .await
            .unwrap()
            .allowed
    );
    txn.rollback().await.unwrap();
}

// Both preview and transactional admission must bind a supplied context even
// with zero effective audience layers and without a facts provider.
#[tokio::test]
async fn create_admission_rejects_mismatched_context_before_policy_reads() {
    let (db, port, topic) = fixture().await;
    let user = Uuid::new_v4();
    let principal = security(user);
    let topics = ForumTopicCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let replies = ForumReplyCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let context = |tenant: Uuid, actor: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "forum-create-context-regression",
        )
    };
    for invalid in [
        context(Uuid::new_v4(), user),
        context(port.tenant, Uuid::new_v4()),
    ] {
        assert!(matches!(
            topics
                .evaluate(
                    rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                    port.category,
                    &principal,
                    Some(invalid.clone())
                )
                .await,
            Err(ForumError::Validation(_))
        ));
        assert!(matches!(
            replies
                .evaluate(
                    rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                    topic.id,
                    &principal,
                    Some(invalid.clone())
                )
                .await,
            Err(ForumError::Validation(_))
        ));
        let txn = db.begin().await.unwrap();
        assert!(matches!(
            topics
                .require_in_tx(
                    &txn,
                    rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                    port.category,
                    &principal,
                    Some(invalid.clone())
                )
                .await,
            Err(ForumError::Validation(_))
        ));
        assert!(matches!(
            replies
                .require_in_tx(
                    &txn,
                    rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                    &topic,
                    &principal,
                    Some(invalid)
                )
                .await,
            Err(ForumError::Validation(_))
        ));
        txn.rollback().await.unwrap();
    }
    assert!(
        port.calls.lock().unwrap().is_empty(),
        "invalid identity must not reach Taxonomy"
    );
    let txn = db.begin().await.unwrap();
    let valid = context(port.tenant, user);
    assert!(
        topics
            .require_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                port.category,
                &principal,
                Some(valid.clone())
            )
            .await
            .unwrap()
            .allowed
    );
    assert!(
        replies
            .require_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(port.tenant).expect("fixture storage"),
                &topic,
                &principal,
                Some(valid)
            )
            .await
            .unwrap()
            .allowed
    );
    txn.rollback().await.unwrap();
}

#[tokio::test]
async fn foreign_category_and_borrowed_topic_are_denied_before_selected_policy_reads() {
    let (db, port, topic) = fixture().await;
    let local = rustok_api::StorageScope::try_from(port.tenant).unwrap();
    let foreign = rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap();
    let user = Uuid::new_v4();
    let principal = security(user);
    let topics = ForumTopicCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let replies = ForumReplyCreateAudienceAuthorizationService::new(db.clone(), None)
        .with_taxonomy_port(Arc::new(port.clone()));
    let foreign_context =
        foreign.port_context(PortActor::user(user.to_string()), "en", "foreign-create");
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        topics.require_in_tx(&txn, foreign, port.category, &principal, Some(foreign_context.clone())).await,
        Err(ForumError::CategoryNotFound(id)) if id == port.category
    ));
    assert!(matches!(
        replies.require_in_tx(&txn, foreign, &topic, &principal, Some(foreign_context)).await,
        Err(ForumError::TopicNotFound(id)) if id == topic.id
    ));
    assert!(
        port.calls.lock().unwrap().is_empty(),
        "foreign binding cannot reach the selected hierarchy"
    );
    let valid = local.port_context(PortActor::user(user.to_string()), "en", "local-create");
    assert!(
        topics
            .require_in_tx(&txn, local, port.category, &principal, Some(valid.clone()))
            .await
            .unwrap()
            .allowed
    );
    assert!(
        replies
            .require_in_tx(&txn, local, &topic, &principal, Some(valid))
            .await
            .unwrap()
            .allowed
    );
    txn.rollback().await.unwrap();
}
