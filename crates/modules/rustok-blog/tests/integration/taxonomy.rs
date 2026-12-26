use std::sync::Arc;

use async_trait::async_trait;
use rustok_blog::dto::{CreateCategoryInput, CreateTagInput, ListCategoriesFilter, ListTagsFilter};
use rustok_blog::{BlogError, CategoryService, TagService};
use rustok_core::{MemoryTransport, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use uuid::Uuid;

use super::fixtures::{TestResult, ensure_blog_schema, setup_blog_test_db};

struct NoopCategoryDeleteCleanup;

#[async_trait]
impl rustok_blog::BlogCategoryDeleteCleanupPort for NoopCategoryDeleteCleanup {
    async fn cleanup_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _tenant_id: rustok_api::StorageScope,
        _category_id: Uuid,
    ) -> Result<(), rustok_blog::BlogError> {
        Ok(())
    }
}

#[tokio::test]
async fn test_category_crud() -> TestResult<()> {
    let db = setup_blog_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = MemoryTransport::new();
    let _receiver = transport.subscribe();
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let category_service = CategoryService::new(db.clone(), event_bus)
        .with_taxonomy_port(rustok_content_orchestration::in_process_blog_taxonomy_port(
            db.clone(),
        ))
        .with_category_delete_cleanup(Arc::new(NoopCategoryDeleteCleanup));

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let category_id = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Technology".to_string(),
                slug: None,
                description: Some("Tech articles".to_string()),
                parent_id: None,
                position: None,
                settings: serde_json::json!({}),
            },
        )
        .await?;

    let category = category_service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            category_id,
            "en",
        )
        .await?;
    assert_eq!(category.name, "Technology");
    assert_eq!(category.slug, "technology");
    assert_eq!(category.description.as_deref(), Some("Tech articles"));

    let (list, total) = category_service
        .list(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            ListCategoriesFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 20,
            },
        )
        .await?;
    assert_eq!(total, 1);
    assert_eq!(list[0].name, "Technology");

    category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            category_id,
            admin.clone(),
        )
        .await?;

    let not_found = category_service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            category_id,
            "en",
        )
        .await
        .expect_err("deleted category should not be found");
    assert!(matches!(not_found, BlogError::CategoryNotFound(_)));

    Ok(())
}

#[tokio::test]
async fn test_tag_crud_and_slug_normalization() -> TestResult<()> {
    let db = setup_blog_test_db().await;
    ensure_blog_schema(&db).await;

    let tag_service = TagService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_taxonomy_port(rustok_content_orchestration::in_process_blog_taxonomy_port(
        db.clone(),
    ));

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let tag_id = tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".to_string(),
                name: "Rust Language".to_string(),
                slug: None,
            },
        )
        .await?;

    let tag = tag_service
        .get_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            tag_id,
            "en",
        )
        .await?;
    assert_eq!(tag.name, "Rust Language");
    assert_eq!(tag.slug, "rust-language");

    let tag_id2 = tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".to_string(),
                name: "Web".to_string(),
                slug: Some("web-custom".to_string()),
            },
        )
        .await?;

    let (list, total) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 20,
            },
        )
        .await?;
    assert_eq!(total, 2);

    tag_service
        .delete_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            tag_id2,
            admin.clone(),
        )
        .await?;

    let (list_after, total_after) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 20,
            },
        )
        .await?;
    assert_eq!(total_after, 1);
    assert_eq!(list_after[0].slug, "rust-language");

    let _ = list;

    Ok(())
}

#[tokio::test]
async fn test_taxonomy_services_enforce_rbac() -> TestResult<()> {
    let db = setup_blog_test_db().await;
    ensure_blog_schema(&db).await;

    let transport = MemoryTransport::new();
    let _receiver = transport.subscribe();
    let event_bus = TransactionalEventBus::new(Arc::new(transport));
    let taxonomy_port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let category_service =
        CategoryService::new(db.clone(), event_bus).with_taxonomy_port(taxonomy_port.clone());
    let tag_service = TagService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db))),
    )
    .with_taxonomy_port(taxonomy_port);

    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

    let denied_category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Denied".to_string(),
                slug: None,
                description: None,
                parent_id: None,
                position: None,
                settings: serde_json::json!({}),
            },
        )
        .await
        .expect_err("customer should not create categories");
    assert!(matches!(denied_category, BlogError::Forbidden(_)));

    let denied_tag = tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            customer,
            CreateTagInput {
                locale: "en".to_string(),
                name: "Denied".to_string(),
                slug: None,
            },
        )
        .await
        .expect_err("customer should not create tags");
    assert!(matches!(denied_tag, BlogError::Forbidden(_)));

    let category_id = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "Allowed".to_string(),
                slug: None,
                description: None,
                parent_id: None,
                position: None,
                settings: serde_json::json!({}),
            },
        )
        .await?;
    let tag_id = tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".to_string(),
                name: "Allowed".to_string(),
                slug: None,
            },
        )
        .await?;

    let category = category_service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            category_id,
            "en",
        )
        .await?;
    let tag = tag_service
        .get_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            tag_id,
            "en",
        )
        .await?;
    assert_eq!(category.name, "Allowed");
    assert_eq!(tag.name, "Allowed");

    Ok(())
}

/// `blog_tag_usage` is derived state: a lost projection row is repaired by the
/// next relation write instead of failing it with an underflow.
#[tokio::test]
async fn tag_usage_projection_is_recomputed_from_relations() -> TestResult<()> {
    use sea_orm::{ConnectionTrait as _, DbBackend, Statement, TransactionTrait as _};

    let db = setup_blog_test_db().await;
    ensure_blog_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let taxonomy_port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let posts = rustok_blog::PostService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(taxonomy_port.clone());
    let tags = TagService::new(db.clone(), event_bus).with_taxonomy_port(taxonomy_port);

    let post_id = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            rustok_blog::dto::CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Tag projection".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("tag-projection".to_string()),
                publish: false,
                tags: vec!["Rust".to_string(), "SeaORM".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await?;

    let (visible_tags, total) = tags
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await?;
    assert_eq!(total, 2, "both tags are linked");
    let tag_ids = visible_tags
        .into_iter()
        .map(|tag| tag.id)
        .collect::<Vec<_>>();
    assert_eq!(tag_ids.len(), 2, "both tags are linked");

    // Simulate drift: the projection rows disappear while the relations stay.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "DELETE FROM blog_tag_usage WHERE tenant_id = ?",
        [tenant_id.into()],
    ))
    .await?;

    let txn = db.begin().await?;
    rustok_blog::replace_post_tag_links_in_tx(
        &txn,
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        post_id,
        &tag_ids,
    )
    .await?;
    txn.commit().await?;

    let summary = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count, MIN(use_count) AS min_use, MAX(use_count) AS max_use FROM blog_tag_usage WHERE tenant_id = ?",
            [tenant_id.into()],
        ))
        .await?
        .expect("aggregate row should exist");
    assert_eq!(summary.try_get::<i64>("", "count")?, 2);
    assert_eq!(summary.try_get::<i32>("", "min_use")?, 1);
    assert_eq!(summary.try_get::<i32>("", "max_use")?, 1);

    Ok(())
}

/// The tag projection is derived state, so the tag's own write path re-derives
/// it: a row whose `canonical_key` no longer matches the Taxonomy owner is
/// repaired by the next tag update instead of staying wrong until the next
/// post save.
#[tokio::test]
async fn updating_a_tag_rederives_its_usage_projection_row() -> TestResult<()> {
    use rustok_taxonomy::{TaxonomyOwnerReader, TaxonomyTermKind};
    use sea_orm::{ConnectionTrait as _, DbBackend, Statement, TransactionTrait as _};

    let db = setup_blog_test_db().await;
    ensure_blog_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let taxonomy_port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let tags =
        TagService::new(db.clone(), events.clone()).with_taxonomy_port(taxonomy_port.clone());
    let posts = rustok_blog::PostService::new(db.clone(), events).with_taxonomy_port(taxonomy_port);

    let tag_id = tags
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".to_string(),
                name: "Zebra".to_string(),
                slug: None,
            },
        )
        .await?;
    posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            rustok_blog::dto::CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Tagged post".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("tag-update-projection".to_string()),
                publish: false,
                tags: vec!["Zebra".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await?;

    // The owner key is read through the Taxonomy owner reader: Blog must not
    // query Taxonomy persistence directly.
    let owner_key = {
        let txn = db.begin().await?;
        let terms = TaxonomyOwnerReader::load_terms_by_ids_in_tx(
            &txn,
            tenant_id,
            TaxonomyTermKind::Tag,
            &[tag_id],
            "en",
            None,
        )
        .await?;
        txn.commit().await?;
        terms
            .into_iter()
            .next()
            .expect("the owner term should exist")
            .canonical_key
    };

    // Simulate drift: the projection keeps a stale key while the relations and
    // the owner term are correct.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE blog_tag_usage SET canonical_key = ? WHERE tenant_id = ? AND tag_id = ?",
        ["stale-key".into(), tenant_id.into(), tag_id.into()],
    ))
    .await?;

    let updated = tags
        .update_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            tag_id,
            admin,
            rustok_blog::dto::UpdateTagInput {
                locale: "en".to_string(),
                name: Some("Aardvark".to_string()),
                slug: None,
            },
        )
        .await?;
    assert_eq!(
        updated.use_count, 1,
        "the mutation acknowledgement includes the transactionally refreshed usage count"
    );

    let projection = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT canonical_key, use_count FROM blog_tag_usage WHERE tenant_id = ? AND tag_id = ?",
            [tenant_id.into(), tag_id.into()],
        ))
        .await?
        .expect("the projection row should still exist");
    let canonical_key: String = projection.try_get("", "canonical_key")?;
    let use_count: i32 = projection.try_get("", "use_count")?;
    assert_eq!(
        canonical_key, owner_key,
        "the projection key is re-derived from the Taxonomy owner"
    );
    assert_eq!(
        use_count, 1,
        "the count is re-read from the relation table, not decremented"
    );

    Ok(())
}
