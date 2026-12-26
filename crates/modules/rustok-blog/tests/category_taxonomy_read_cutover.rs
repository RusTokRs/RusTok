use std::sync::Arc;

use rustok_blog::BlogModule;
use rustok_blog::dto::{CreateCategoryInput, ListCategoriesFilter};
use rustok_blog::services::CategoryService;
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::DatabaseConnection;
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

async fn setup() -> DatabaseConnection {
    let db = rustok_test_utils::db::setup_test_db().await;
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
    for migration in BlogModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("blog migration should apply");
    }
    db
}

fn service(db: &DatabaseConnection) -> CategoryService {
    CategoryService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_taxonomy_port(rustok_content_orchestration::in_process_blog_taxonomy_port(
        db.clone(),
    ))
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

async fn create_category(
    service: &CategoryService,
    tenant_id: Uuid,
    name: &str,
    parent_id: Option<Uuid>,
    position: i32,
    settings: serde_json::Value,
) -> Uuid {
    service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: name.to_string(),
                slug: Some(name.to_ascii_lowercase().replace(' ', "-")),
                description: Some(format!("{name} description")),
                parent_id,
                position: Some(position),
                settings,
            },
        )
        .await
        .expect("Blog category should be created")
}

#[tokio::test]
async fn public_get_and_list_use_taxonomy_copy_and_placement_after_storage_retirement() {
    let db = setup().await;
    let manager = SchemaManager::new(&db);
    assert!(
        !manager
            .has_table("blog_category_translations")
            .await
            .expect("legacy translation table lookup should succeed")
    );

    let service = service(&db);
    let tenant_id = Uuid::new_v4();

    let root = create_category(
        &service,
        tenant_id,
        "Root",
        None,
        0,
        serde_json::json!({"layout": "root"}),
    )
    .await;
    let _other_root = create_category(
        &service,
        tenant_id,
        "Other Root",
        None,
        1,
        serde_json::json!({}),
    )
    .await;
    let child = create_category(
        &service,
        tenant_id,
        "Child",
        Some(root),
        0,
        serde_json::json!({"layout": "blog-owned"}),
    )
    .await;

    let read = service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            child,
            "ar",
        )
        .await
        .expect("Taxonomy-backed category get should succeed");
    assert_eq!(read.locale, "ar");
    assert_eq!(read.effective_locale, "en");
    assert_eq!(read.name, "Child");
    assert_eq!(read.slug, "child");
    assert_eq!(read.parent_id, Some(root));
    assert_eq!(read.position, 0);
    assert_eq!(read.settings, serde_json::json!({"layout": "blog-owned"}));

    let (items, total) = service
        .list(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            ListCategoriesFilter {
                locale: Some("ar".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Taxonomy-backed category list should succeed");
    assert_eq!(total, 3);
    let child_item = items
        .iter()
        .find(|item| item.id == child)
        .expect("child should remain in Blog membership list");
    assert_eq!(child_item.effective_locale, "en");
    assert_eq!(child_item.name, "Child");
    assert_eq!(child_item.slug, "child");
    assert_eq!(child_item.parent_id, Some(root));
    assert_eq!(child_item.position, 0);
    assert_eq!(
        child_item.settings,
        serde_json::json!({"layout": "blog-owned"})
    );
}

#[tokio::test]
async fn public_directory_includes_all_tenant_categories_without_posts_or_settings() {
    let db = setup().await;
    let service = service(&db);
    let tenant_id = Uuid::new_v4();

    let root = create_category(
        &service,
        tenant_id,
        "Root",
        None,
        0,
        serde_json::json!({"layout": "private-setting"}),
    )
    .await;
    let child = create_category(
        &service,
        tenant_id,
        "Child",
        Some(root),
        0,
        serde_json::json!({}),
    )
    .await;
    let mut expected = vec![root, child];
    for position in 1..=7 {
        expected.push(
            create_category(
                &service,
                tenant_id,
                &format!("Topic {position}"),
                None,
                position,
                serde_json::json!({}),
            )
            .await,
        );
    }

    create_category(
        &service,
        Uuid::new_v4(),
        "Other Tenant",
        None,
        0,
        serde_json::json!({}),
    )
    .await;

    let directory = service
        .public_directory(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "ar",
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        directory.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        expected
    );
    let roots = service
        .public_directory(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "ar",
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        roots.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        expected
            .into_iter()
            .filter(|id| *id != child)
            .collect::<Vec<_>>(),
    );
    assert_eq!(directory[1].name, "Child");
    assert!(directory.iter().all(|entry| entry.effective_locale == "en"));
    assert_eq!(
        serde_json::to_value(&directory[0]).unwrap(),
        serde_json::json!({
            "id": root, "name": "Root", "effectiveLocale": "en"
        })
    );
}
