use std::sync::Arc;

use rustok_blog::{
    BlogModule, CategoryService, CreateCategoryInput, CreatePostInput, PostListQuery, PostService,
    PublicFeaturedSelection, PublicLatestSelection, PublicPostsPageQuery,
};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

async fn setup_blog_test_db() -> DatabaseConnection {
    let db_url = format!(
        "sqlite:file:blog_post_category_name_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(db_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    Database::connect(options)
        .await
        .expect("blog category-name sqlite database should connect")
}

async fn ensure_schema(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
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
    for migration in BlogModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("blog migration should apply");
    }
}

fn event_bus(db: &DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())))
}

#[tokio::test]
async fn post_category_name_projects_across_detail_and_list_paths() {
    let db = setup_blog_test_db().await;
    ensure_schema(&db).await;
    let manager = SchemaManager::new(&db);
    assert!(
        !manager
            .has_table("blog_category_translations")
            .await
            .expect("legacy translation table lookup should succeed"),
        "post Category projection contract must run after donor storage retirement"
    );

    let bus = event_bus(&db);
    let port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let category_service =
        CategoryService::new(db.clone(), bus.clone()).with_taxonomy_port(port.clone());
    let post_service = PostService::new(db.clone(), bus).with_taxonomy_port(port);
    let tenant_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let category_id = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreateCategoryInput {
                locale: "de".to_string(),
                name: "Nachrichten".to_string(),
                slug: Some("nachrichten".to_string()),
                description: None,
                parent_id: None,
                position: Some(0),
                settings: serde_json::json!({}),
            },
        )
        .await
        .expect("category should be created");

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "de".to_string(),
                title: "Kategorie im Post".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("kategorie-im-post".to_string()),
                publish: true,
                tags: Vec::new(),
                category_id: Some(category_id),
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");

    let detail = post_service
        .get_post_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin.clone(),
            post_id,
            "fr",
            Some("de"),
        )
        .await
        .expect("detail should resolve Taxonomy category name through fallback");
    assert_eq!(detail.category_id, Some(category_id));
    assert_eq!(detail.category_name.as_deref(), Some("Nachrichten"));

    let listed = post_service
        .list_posts_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin,
            PostListQuery {
                locale: Some("fr".to_string()),
                per_page: Some(10),
                ..Default::default()
            },
            Some("de"),
        )
        .await
        .expect("authenticated list should resolve Taxonomy category name");
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].category_id, Some(category_id));
    assert_eq!(
        listed.items[0].category_name.as_deref(),
        Some("Nachrichten")
    );

    let public = post_service
        .list_public_visible_keyset(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            PublicPostsPageQuery {
                locale: Some("fr".to_string()),
                per_page: Some(10),
                ..Default::default()
            },
            Some("de"),
            None,
        )
        .await
        .expect("public list should resolve Taxonomy category name");
    assert_eq!(public.items.len(), 1);
    assert_eq!(public.items[0].category_id, Some(category_id));
    assert_eq!(
        public.items[0].category_name.as_deref(),
        Some("Nachrichten")
    );

    let latest = post_service
        .public_editorial_feed(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "fr",
            Some("de"),
            None,
            PublicFeaturedSelection::Omit,
            PublicLatestSelection::Category(category_id),
        )
        .await
        .expect("editorial latest is filtered by the canonical category");
    assert_eq!(latest.latest.len(), 1);
    assert_eq!(latest.latest[0].id, post_id);
    assert_eq!(
        latest.latest[0].category_name.as_deref(),
        Some("Nachrichten")
    );

    // Filtering does not change the independent featured selection, and the
    // featured post is never repeated even when it matches the category.
    let selection = PublicFeaturedSelection::ArticleSlug("kategorie-im-post");
    for raw in [
        category_id.to_string(),
        Uuid::new_v4().to_string(),
        "invalid".into(),
    ] {
        let feed = post_service
            .public_editorial_feed(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "fr",
                Some("de"),
                None,
                selection,
                PublicLatestSelection::from_settings(true, Some(&raw)),
            )
            .await
            .unwrap();
        assert_eq!(feed.featured.unwrap().id, post_id);
        assert!(feed.latest.is_empty());
    }
}
