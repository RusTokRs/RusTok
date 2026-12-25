#![cfg(all(feature = "mod-forum", feature = "mod-taxonomy"))]

// The selected Taxonomy owner, not Forum's detached no-op fixture, owns
// category copy, available locales and the effective presentation locale.
use rustok_core::{MigrationSource, SecurityContext, UserRole, events::TransactionalEventBus};
use rustok_forum::{CategoryService, CreateCategoryInput, ForumModule, UpdateCategoryInput};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectionTrait, Database};
use sea_orm_migration::SchemaManager;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn category_list_exposes_requested_effective_and_available_locales() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
    )
    .await
    .unwrap();
    let schema = SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
        migration.up(&schema).await.unwrap();
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&schema).await.unwrap();
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .unwrap();
    for migration in ForumModule.migrations() {
        migration.up(&schema).await.unwrap();
    }
    let tenant_id = Uuid::new_v4();
    let service = CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_event_bus(TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db),
        )));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let category = service
        .create(
            tenant_id,
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: Some("General discussion".to_string()),
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    service
        .update(
            tenant_id,
            category.id,
            admin.clone(),
            UpdateCategoryInput {
                locale: "ru".to_string(),
                name: Some("Общее".to_string()),
                slug: Some("obschee".to_string()),
                description: Some("Общие обсуждения".to_string()),
                icon: None,
                color: None,
                position: None,
                moderated: None,
            },
        )
        .await
        .expect("ru category translation should be saved");

    let (items, total) = service
        .list_paginated_with_locale_fallback(tenant_id, admin, "fr-FR", 1, 20, Some("ru"))
        .await
        .expect("category list should load");

    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].requested_locale, "fr-FR");
    assert_eq!(items[0].locale, "fr-FR");
    assert_eq!(items[0].effective_locale, "ru");
    assert_eq!(
        items[0].available_locales,
        vec!["en".to_string(), "ru".to_string()]
    );
    assert_eq!(items[0].name, "Общее");
    assert_eq!(items[0].slug, "obschee");
}
