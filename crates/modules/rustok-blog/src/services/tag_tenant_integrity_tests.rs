use std::sync::Arc;

use chrono::Utc;
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::{TaxonomyModule, TaxonomyService, TaxonomyTermKind};
use rustok_test_utils::setup_test_db;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

use crate::{CreatePostInput, PostService, entities::blog_post_tag};

async fn setup_schema() -> sea_orm::DatabaseConnection {
    let db = setup_test_db().await;
    let manager = SchemaManager::new(&db);

    SysEventsMigration
        .up(&manager)
        .await
        .expect("outbox migration should apply");
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("taxonomy migration should apply");
    }
    for migration in crate::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("blog migration should apply");
    }

    db
}

fn create_input(slug: &str) -> CreatePostInput {
    CreatePostInput {
        command_id: uuid::Uuid::new_v4(),
        locale: "en".to_string(),
        title: format!("Post {slug}"),
        content: crate::richtext::article_document_from_plain_text("Body"),
        excerpt: None,
        slug: Some(slug.to_string()),
        publish: false,
        tags: Vec::new(),
        category_id: None,
        featured_image_url: None,
        seo_title: None,
        seo_description: None,
        channel_slugs: None,
        metadata: None,
        scheduled_at: None,
    }
}

#[tokio::test]
async fn storage_rejects_cross_tenant_blog_post_tag_attachment() {
    let db = setup_schema().await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = PostService::new(db.clone(), event_bus);
    let taxonomy = TaxonomyService::new(db.clone());

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let admin_a = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let admin_b = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let post_a = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_a).unwrap(),
            admin_a,
            create_input("tenant-a"),
        )
        .await
        .expect("tenant A post should be created");
    let post_b = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_b).unwrap(),
            admin_b,
            create_input("tenant-b"),
        )
        .await
        .expect("tenant B post should be created");

    let txn = db.begin().await.expect("transaction should open");
    let tag_a_ids = taxonomy
        .ensure_terms_for_module_in_tx(
            &txn,
            tenant_a,
            TaxonomyTermKind::Tag,
            "blog",
            "en",
            &["alpha".to_string()],
        )
        .await
        .expect("tenant A tag should be created");
    let tag_b_ids = taxonomy
        .ensure_terms_for_module_in_tx(
            &txn,
            tenant_b,
            TaxonomyTermKind::Tag,
            "blog",
            "en",
            &["beta".to_string()],
        )
        .await
        .expect("tenant B tag should be created");
    crate::services::replace_post_tag_links_in_tx(
        &txn,
        rustok_api::StorageScope::try_from(tenant_a).unwrap(),
        post_a,
        &tag_a_ids,
    )
    .await
    .expect("tenant A tag link should persist");
    crate::services::replace_post_tag_links_in_tx(
        &txn,
        rustok_api::StorageScope::try_from(tenant_b).unwrap(),
        post_b,
        &tag_b_ids,
    )
    .await
    .expect("tenant B tag link should persist");
    txn.commit().await.expect("tag attachments should commit");

    let relation_a = blog_post_tag::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_a)
                .unwrap()
                .predicate::<blog_post_tag::Entity>(),
        )
        .filter(blog_post_tag::Column::PostId.eq(post_a))
        .one(&db)
        .await
        .expect("tenant A relation query should succeed")
        .expect("tenant A relation should exist");
    let relation_b = blog_post_tag::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_b)
                .unwrap()
                .predicate::<blog_post_tag::Entity>(),
        )
        .filter(blog_post_tag::Column::PostId.eq(post_b))
        .one(&db)
        .await
        .expect("tenant B relation query should succeed")
        .expect("tenant B relation should exist");

    assert_eq!(relation_a.post_id, post_a);
    assert_eq!(relation_b.post_id, post_b);
    let tx = db.begin().await.unwrap();
    let error = rustok_api::StorageScope::try_from(tenant_a)
        .unwrap()
        .insert_on::<blog_post_tag::Entity>(
            &tx,
            [blog_post_tag::Model {
                post_id: post_a,
                tag_id: relation_b.tag_id,
                created_at: Utc::now().into(),
            }],
        )
        .await
        .expect_err("cross-tenant tag attachment must be rejected by storage");

    tx.rollback().await.unwrap();
    assert!(
        error.to_string().contains("tenant")
            || error.to_string().contains("foreign key")
            || error.to_string().contains("constraint")
    );
}
