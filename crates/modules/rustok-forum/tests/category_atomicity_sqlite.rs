use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, ForumModule, UpdateCategoryInput,
    entities::{forum_category, forum_category_lifecycle},
};
use rustok_outbox::OutboxModule;
use rustok_taxonomy::{TaxonomyModule, entities::taxonomy_term_translation};
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait,
    QueryFilter,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn sqlite_category_writes_are_atomic_with_translations() -> TestResult<()> {
    let db = setup_sqlite().await?;
    let service = CategoryService::new(db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(db.clone()),
    );
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id)?;

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_category_translation_insert
BEFORE INSERT ON taxonomy_term_translations
FOR EACH ROW
BEGIN
    SELECT RAISE(ABORT, 'forced category translation insert failure');
END
"#,
    )
    .await?;

    let failed_create = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            create_input("Atomic create", "atomic-create", 1),
        )
        .await;
    assert!(
        failed_create.is_err(),
        "forced translation failure must make category creation fail"
    );
    assert!(
        rustok_api::StorageScope::try_from(tenant_id)
            .expect("fixture storage")
            .rows::<forum_category::Entity>()
            .all(&db)
            .await?
            .is_empty(),
        "category row must roll back when its initial translation fails"
    );

    execute(
        &db,
        "DROP TRIGGER forum_test_reject_category_translation_insert",
    )
    .await?;

    let category = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            create_input("Original category", "original-category", 3),
        )
        .await?;

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_category_translation_update
BEFORE UPDATE ON taxonomy_term_translations
FOR EACH ROW
BEGIN
    SELECT RAISE(ABORT, 'forced category translation update failure');
END
"#,
    )
    .await?;

    let failed_update = service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin_security(),
            UpdateCategoryInput {
                locale: "en".to_string(),
                name: Some("Changed category".to_string()),
                slug: Some("changed-category".to_string()),
                description: Some("changed description".to_string()),
                icon: None,
                color: None,
                position: None,
                moderated: Some(true),
            },
        )
        .await;
    assert!(
        failed_update.is_err(),
        "forced translation update failure must make category update fail"
    );
    let persisted = load_category(&db, tenant_id, category.id).await?;
    assert!(!persisted.moderated);
    let category_view = service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            category.id,
            "en",
        )
        .await?;
    assert_eq!(category_view.position, 3);
    assert!(
        taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.eq(category.id))
            .filter(taxonomy_term_translation::Column::Name.eq("Changed category"))
            .one(&db)
            .await?
            .is_none(),
        "failed update must not leak changed localized copy"
    );

    execute(
        &db,
        "DROP TRIGGER forum_test_reject_category_translation_update",
    )
    .await?;

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_new_category_locale
BEFORE INSERT ON taxonomy_term_translations
FOR EACH ROW
WHEN NEW.locale = 'fr'
BEGIN
    SELECT RAISE(ABORT, 'forced new category locale failure');
END
"#,
    )
    .await?;

    let failed_locale_insert = service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin_security(),
            UpdateCategoryInput {
                locale: "fr".to_string(),
                name: Some("Catégorie modifiée".to_string()),
                slug: Some("categorie-modifiee".to_string()),
                description: None,
                icon: None,
                color: None,
                position: None,
                moderated: Some(true),
            },
        )
        .await;
    assert!(
        failed_locale_insert.is_err(),
        "forced new-locale failure must make category update fail"
    );
    let persisted = load_category(&db, tenant_id, category.id).await?;
    assert!(!persisted.moderated);
    let category_view = service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            category.id,
            "en",
        )
        .await?;
    assert_eq!(category_view.position, 3);
    assert!(
        taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.eq(category.id))
            .filter(taxonomy_term_translation::Column::Locale.eq("fr"))
            .one(&db)
            .await?
            .is_none(),
        "failed locale insert must not leak a translation"
    );

    execute(&db, "DROP TRIGGER forum_test_reject_new_category_locale").await?;

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_category_archive
BEFORE INSERT ON forum_category_lifecycle
FOR EACH ROW
BEGIN
    SELECT RAISE(ABORT, 'forced category archive failure');
END
"#,
    )
    .await?;

    let failed_archive = service.delete(storage, category.id, admin_security()).await;
    assert!(
        failed_archive.is_err(),
        "forced lifecycle failure must make category deletion/archive fail"
    );
    load_category(&db, tenant_id, category.id).await?;
    assert!(
        taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.eq(category.id))
            .one(&db)
            .await?
            .is_some(),
        "normal category deletion must preserve translations"
    );
    assert!(
        storage
            .rows::<forum_category_lifecycle::Entity>()
            .filter(forum_category_lifecycle::Column::CategoryId.eq(category.id))
            .one(&db)
            .await?
            .is_none(),
        "failed category archive must not leak lifecycle state"
    );

    execute(&db, "DROP TRIGGER forum_test_reject_category_archive").await?;

    service
        .delete(storage, category.id, admin_security())
        .await?;
    assert!(
        storage
            .rows::<forum_category_lifecycle::Entity>()
            .filter(forum_category_lifecycle::Column::CategoryId.eq(category.id))
            .one(&db)
            .await?
            .is_some(),
        "successful category deletion must archive the category"
    );
    load_category(&db, tenant_id, category.id).await?;

    Ok(())
}

#[tokio::test]
async fn sqlite_category_topic_policy_is_atomic_with_category_create_and_update() -> TestResult<()>
{
    let db = setup_sqlite().await?;
    let service = CategoryService::new(db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(db.clone()),
    );
    let tenant_id = Uuid::new_v4();

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_category_policy_insert
BEFORE INSERT ON forum_category_policies
FOR EACH ROW
BEGIN
    SELECT RAISE(ABORT, 'forced category policy insert failure');
END
"#,
    )
    .await?;

    let failed_create = service
        .create_with_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            create_input("Atomic policy", "atomic-policy", 0),
            Some(false),
        )
        .await;
    assert!(
        failed_create.is_err(),
        "a category must not be committed when its initial topic policy fails"
    );
    assert!(
        rustok_api::StorageScope::try_from(tenant_id)
            .expect("fixture storage")
            .rows::<forum_category::Entity>()
            .all(&db)
            .await?
            .is_empty(),
        "category insert must roll back with its failed topic policy"
    );

    execute(&db, "DROP TRIGGER forum_test_reject_category_policy_insert").await?;

    let category = service
        .create_with_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            create_input("Original category", "original-category", 0),
            Some(false),
        )
        .await?;
    assert!(
        !service
            .topic_policy(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                category.id,
                admin_security()
            )
            .await?
            .allows_topics
    );

    execute(
        &db,
        r#"
CREATE TRIGGER forum_test_reject_category_policy_update
BEFORE UPDATE ON forum_category_policies
FOR EACH ROW
BEGIN
    SELECT RAISE(ABORT, 'forced category policy update failure');
END
"#,
    )
    .await?;

    let update_input = || UpdateCategoryInput {
        locale: "en".to_string(),
        name: Some("Changed category".to_string()),
        slug: Some("changed-category".to_string()),
        description: Some("changed description".to_string()),
        icon: None,
        color: None,
        position: None,
        moderated: Some(true),
    };
    let failed_update = service
        .update_with_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin_security(),
            update_input(),
            Some(true),
        )
        .await;
    assert!(
        failed_update.is_err(),
        "category metadata must not commit when its topic policy update fails"
    );

    let persisted = load_category(&db, tenant_id, category.id).await?;
    assert!(!persisted.moderated);
    let category_view = service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            category.id,
            "en",
        )
        .await?;
    assert_eq!(category_view.name, "Original category");
    assert!(
        !service
            .topic_policy(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                category.id,
                admin_security()
            )
            .await?
            .allows_topics,
        "the old topic policy must survive the failed update"
    );

    execute(&db, "DROP TRIGGER forum_test_reject_category_policy_update").await?;

    service
        .update_with_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category.id,
            admin_security(),
            update_input(),
            Some(true),
        )
        .await?;
    let updated = service
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin_security(),
            category.id,
            "en",
        )
        .await?;
    assert_eq!(updated.name, "Changed category");
    assert!(updated.moderated);
    assert!(
        service
            .topic_policy(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                category.id,
                admin_security()
            )
            .await?
            .allows_topics
    );

    Ok(())
}

fn create_input(name: &str, slug: &str, position: i32) -> CreateCategoryInput {
    CreateCategoryInput {
        locale: "en".to_string(),
        name: name.to_string(),
        slug: slug.to_string(),
        description: None,
        icon: None,
        color: None,
        parent_id: None,
        position: Some(position),
        moderated: false,
    }
}

fn admin_security() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

async fn load_category(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> TestResult<forum_category::Model> {
    rustok_api::StorageScope::try_from(tenant_id)
        .expect("fixture storage")
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.eq(category_id))
        .one(db)
        .await?
        .ok_or_else(|| std::io::Error::other(format!("category {category_id} is missing")))
        .map_err(Into::into)
}

async fn setup_sqlite() -> TestResult<DatabaseConnection> {
    let url = format!(
        "sqlite:file:forum_category_atomicity_{}?mode=memory&cache=shared",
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

async fn execute(db: &DatabaseConnection, sql: impl Into<String>) -> TestResult<()> {
    db.execute_unprepared(&sql.into()).await?;
    Ok(())
}
