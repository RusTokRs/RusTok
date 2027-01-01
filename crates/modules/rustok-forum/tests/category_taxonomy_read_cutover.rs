use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{CategoryService, CreateCategoryInput, ForumModule, entities::forum_category};
use rustok_outbox::OutboxModule;
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectOptions, ConnectionTrait, Database,
    DatabaseConnection, EntityTrait, QueryFilter,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn forum_category_get_and_list_read_canonical_taxonomy_copy_and_presentation()
-> TestResult<()> {
    let db = setup().await?;
    let service = CategoryService::new(db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(db.clone()),
    );
    let tenant_id = Uuid::new_v4();

    let root = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin(),
            create_input("General", "general", None, 0, None, None),
        )
        .await?;
    let support = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin(),
            create_input(
                "Support",
                "support",
                Some(root.id),
                0,
                Some("life-buoy"),
                Some("#112233"),
            ),
        )
        .await?;

    let legacy_category = rustok_api::StorageScope::try_from(tenant_id)
        .expect("fixture storage")
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.eq(support.id))
        .one(&db)
        .await?
        .expect("legacy Forum policy row must remain");
    let mut legacy_category: forum_category::ActiveModel = legacy_category.into();
    legacy_category.moderated = Set(true);
    legacy_category.update(&db).await?;

    let category = service
        .get_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin(),
            support.id,
            "fr-CA",
            Some("en"),
        )
        .await?;
    assert_eq!(category.id, support.id);
    assert_eq!(category.effective_locale, "en");
    assert_eq!(category.available_locales, vec!["en".to_string()]);
    assert_eq!(category.name, "Support");
    assert_eq!(category.slug, "support");
    assert_eq!(category.description, None);
    assert_eq!(category.icon.as_deref(), Some("life-buoy"));
    assert_eq!(category.color.as_deref(), Some("#112233"));
    assert_eq!(category.parent_id, Some(root.id));
    assert_eq!(category.position, 0);
    assert_eq!(category.topic_count, 0);
    assert_eq!(category.reply_count, 0);
    assert!(category.moderated);

    let (items, total) = service
        .list_paginated_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin(),
            "fr-CA",
            1,
            100,
            Some("en"),
        )
        .await?;
    assert_eq!(total, 2);
    let support_item = items
        .iter()
        .find(|item| item.id == support.id)
        .expect("Support must remain in the Forum-owned category page");
    assert_eq!(support_item.effective_locale, "en");
    assert_eq!(support_item.available_locales, vec!["en".to_string()]);
    assert_eq!(support_item.name, "Support");
    assert_eq!(support_item.slug, "support");
    assert_eq!(support_item.description, None);
    assert_eq!(support_item.icon.as_deref(), Some("life-buoy"));
    assert_eq!(support_item.color.as_deref(), Some("#112233"));
    assert_eq!(support_item.topic_count, 0);
    assert_eq!(support_item.reply_count, 0);

    Ok(())
}

fn create_input(
    name: &str,
    slug: &str,
    parent_id: Option<Uuid>,
    position: i32,
    icon: Option<&str>,
    color: Option<&str>,
) -> CreateCategoryInput {
    CreateCategoryInput {
        locale: "en".to_string(),
        name: name.to_string(),
        slug: slug.to_string(),
        description: None,
        icon: icon.map(ToOwned::to_owned),
        color: color.map(ToOwned::to_owned),
        parent_id,
        position: Some(position),
        moderated: false,
    }
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

async fn setup() -> TestResult<DatabaseConnection> {
    let url = format!(
        "sqlite:file:forum_category_taxonomy_read_cutover_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    db.execute_unprepared(
        "CREATE TABLE users (\
            id TEXT NOT NULL PRIMARY KEY, \
            tenant_id TEXT NOT NULL, \
            UNIQUE (tenant_id, id)\
        )",
    )
    .await?;
    let manager = SchemaManager::new(&db);

    for migration in OutboxModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in ForumModule.migrations() {
        migration.up(&manager).await?;
    }
    Ok(db)
}
