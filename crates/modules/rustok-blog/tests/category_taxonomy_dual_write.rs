use std::sync::Arc;

use rustok_blog::{
    BlogError, BlogModule, CategoryService, CreateCategoryInput, ListCategoriesFilter,
    UpdateCategoryInput,
};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::{
    SyncModuleCategoryInput, TaxonomyModule,
    entities::{taxonomy_term, taxonomy_term_alias, taxonomy_term_translation},
    sync_module_category_with_owned_aliases_in_tx,
};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};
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
    use rustok_content_orchestration::in_process_blog_taxonomy_port;

    CategoryService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_taxonomy_port(in_process_blog_taxonomy_port(db.clone()))
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

fn create_input(name: &str, slug: &str) -> CreateCategoryInput {
    CreateCategoryInput {
        locale: "en".to_string(),
        name: name.to_string(),
        slug: Some(slug.to_string()),
        description: Some(format!("{name} description")),
        parent_id: None,
        position: Some(0),
        settings: serde_json::json!({"layout": "blog-owned"}),
    }
}

#[tokio::test]
async fn category_commands_use_taxonomy_after_legacy_storage_retirement() {
    let db = setup().await;
    let manager = SchemaManager::new(&db);
    assert!(
        !manager
            .has_table("blog_category_translations")
            .await
            .expect("legacy mirror table lookup should succeed"),
        "Blog Category donor translation storage must be retired"
    );
    assert!(
        !manager
            .has_table("blog_translation_changes")
            .await
            .expect("legacy change-journal table lookup should succeed"),
        "Blog Category Translation change journal must be retired"
    );

    let service = service(&db);
    let tenant_id = Uuid::new_v4();

    let category_id = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            create_input("Support", "support"),
        )
        .await
        .expect("Blog category create should write canonical Taxonomy state without donor tables");

    let term = taxonomy_term::Entity::find_by_id(category_id)
        .one(&db)
        .await
        .expect("Taxonomy identity read should succeed")
        .expect("same-ID Taxonomy Category should exist");
    assert_eq!(term.tenant_id, tenant_id);
    assert_eq!(term.scope_value, "blog");
    assert_eq!(term.canonical_key, format!("blog-category-{category_id}"));

    let initial = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_translation::Column::TermId.eq(category_id))
        .filter(taxonomy_term_translation::Column::Locale.eq("en"))
        .one(&db)
        .await
        .expect("Taxonomy localized copy read should succeed")
        .expect("Taxonomy localized copy should exist");
    assert_eq!(initial.name, "Support");
    assert_eq!(initial.slug, "support");

    let term = taxonomy_term::Entity::find_by_id(category_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .one(&db)
        .await
        .expect("taxonomy term read should succeed")
        .expect("same-ID Taxonomy term should exist");
    assert_eq!(term.id, category_id);

    let updated_response = service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            category_id,
            admin(),
            UpdateCategoryInput {
                locale: "en".to_string(),
                name: Some("Help".to_string()),
                slug: Some("help".to_string()),
                description: rustok_api::Patch::Set("Help centre".to_string()),
                settings: None,
            },
        )
        .await
        .expect("Blog category update should write canonical Taxonomy state without donor tables");
    assert_eq!(updated_response.name, "Help");
    assert_eq!(updated_response.slug, "help");
    assert_eq!(updated_response.description.as_deref(), Some("Help centre"));

    let updated = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_translation::Column::TermId.eq(category_id))
        .filter(taxonomy_term_translation::Column::Locale.eq("en"))
        .one(&db)
        .await
        .expect("updated Taxonomy copy read should succeed")
        .expect("updated Taxonomy copy should exist");
    assert_eq!(updated.name, "Help");
    assert_eq!(updated.slug, "help");
    assert_eq!(updated.description.as_deref(), Some("Help centre"));

    let old_route = taxonomy_term_alias::Entity::find()
        .filter(taxonomy_term_alias::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_alias::Column::TermId.eq(category_id))
        .filter(taxonomy_term_alias::Column::Locale.eq("en"))
        .filter(taxonomy_term_alias::Column::Slug.eq("support"))
        .one(&db)
        .await
        .expect("Taxonomy alias read should succeed");
    assert!(
        old_route.is_some(),
        "Taxonomy must own historical Blog route aliases"
    );

    let settings_only = service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            category_id,
            admin(),
            UpdateCategoryInput {
                locale: "en".to_string(),
                name: None,
                slug: None,
                description: rustok_api::Patch::Keep,
                settings: Some(serde_json::json!({"layout": "canonical-only"})),
            },
        )
        .await
        .expect("settings-only update must read canonical copy without donor tables");
    assert_eq!(settings_only.name, "Help");
    assert_eq!(settings_only.slug, "help");
    assert_eq!(settings_only.description.as_deref(), Some("Help centre"));
    assert_eq!(
        settings_only.settings,
        serde_json::json!({"layout": "canonical-only"})
    );

    let canonical_after_settings = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_translation::Column::TermId.eq(category_id))
        .filter(taxonomy_term_translation::Column::Locale.eq("en"))
        .one(&db)
        .await
        .expect("canonical copy read after settings update should succeed")
        .expect("canonical copy must survive settings-only update");
    assert_eq!(canonical_after_settings.name, "Help");
    assert_eq!(canonical_after_settings.slug, "help");
    assert_eq!(
        canonical_after_settings.description.as_deref(),
        Some("Help centre")
    );
}

#[tokio::test]
async fn taxonomy_route_conflict_rolls_back_blog_create() {
    let db = setup().await;
    let service = service(&db);
    let tenant_id = Uuid::new_v4();
    let taxonomy_owner_id = Uuid::new_v4();

    let txn = db
        .begin()
        .await
        .expect("Taxonomy owner transaction should begin");
    sync_module_category_with_owned_aliases_in_tx(
        &txn,
        tenant_id,
        SyncModuleCategoryInput {
            category_id: taxonomy_owner_id,
            module_scope: "blog".to_string(),
            canonical_key: format!("blog-route-owner-{taxonomy_owner_id}"),
            locale: "en".to_string(),
            name: "Route owner".to_string(),
            slug: "route-owner".to_string(),
            aliases: vec!["reserved".to_string()],
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await
    .expect("Taxonomy route owner should be created");
    txn.commit()
        .await
        .expect("Taxonomy route owner transaction should commit");

    let before_categories = service
        .list(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            ListCategoriesFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Blog category list should succeed")
        .1;

    let error = service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            create_input("Reserved", "reserved"),
        )
        .await
        .expect_err("Taxonomy historical route ownership must reject Blog create");
    assert!(matches!(error, BlogError::Conflict(_)));

    assert_eq!(
        service
            .list(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin(),
                ListCategoriesFilter {
                    locale: Some("en".to_string()),
                    page: 1,
                    per_page: 100,
                },
            )
            .await
            .expect("Blog category list after rollback should succeed")
            .1,
        before_categories,
        "failed Taxonomy synchronization must roll back the Blog category row"
    );
}
