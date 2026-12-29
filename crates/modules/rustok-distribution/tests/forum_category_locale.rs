#![cfg(all(feature = "mod-forum", feature = "mod-taxonomy"))]

// The selected Taxonomy owner, not Forum's detached no-op fixture, owns
// category copy, available locales and the effective presentation locale.
use rustok_api::StorageScope;
use rustok_core::{MigrationSource, SecurityContext, UserRole, events::TransactionalEventBus};
use rustok_forum::{
    CategoryService, CreateCategoryInput, ForumCategoryRouteDisposition, ForumCategoryRouteService,
    ForumError, ForumModule, UpdateCategoryInput,
};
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
    let storage = StorageScope::try_from(tenant_id).unwrap();
    let taxonomy_port = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
    let service = CategoryService::new(db.clone())
        .with_taxonomy_port(taxonomy_port.clone())
        .with_event_bus(TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        )));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let initial = CreateCategoryInput {
        locale: "en".to_string(),
        name: "General".to_string(),
        slug: "general".to_string(),
        description: Some("General discussion".to_string()),
        icon: None,
        color: None,
        parent_id: None,
        position: Some(0),
        moderated: false,
    };

    let category = service
        .create(storage, admin.clone(), initial.clone())
        .await
        .expect("category should be created");

    service
        .update(
            storage,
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
        .list_paginated_with_locale_fallback(tenant_id, admin.clone(), "fr-FR", 1, 20, Some("ru"))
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

    let other_storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let other = service
        .create(other_storage, admin.clone(), initial)
        .await
        .unwrap();
    let rename = UpdateCategoryInput {
        locale: "en".into(),
        slug: Some("discussion".into()),
        ..Default::default()
    };
    assert!(matches!(
        service.update(other_storage, category.id, admin.clone(), rename.clone()).await,
        Err(ForumError::CategoryNotFound(id)) if id == category.id
    ));
    let explicit = service
        .update(storage, category.id, admin.clone(), rename)
        .await
        .unwrap();
    assert_eq!(explicit.slug, "discussion");
    let derived = service
        .update(
            storage,
            category.id,
            admin.clone(),
            UpdateCategoryInput {
                locale: "en".into(),
                name: Some("Help center".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(derived.slug, "help-center");

    let routes = ForumCategoryRouteService::new(db).with_port(taxonomy_port);
    for old_slug in ["general", "discussion"] {
        let resolution = routes.resolve(storage, "en", old_slug, None).await.unwrap();
        assert_eq!(
            resolution.disposition,
            ForumCategoryRouteDisposition::Redirect
        );
        assert_eq!(resolution.canonical.category_id, category.id);
        assert_eq!(resolution.canonical.path, "/en/forum/c/help-center");
    }
    let child = service
        .create(
            storage,
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Child".into(),
                slug: "child".into(),
                parent_id: Some(category.id),
                position: Some(0),
                description: None,
                icon: None,
                color: None,
                moderated: false,
            },
        )
        .await
        .unwrap();
    let archived = service
        .archive_subtree(storage, category.id, admin.clone())
        .await
        .unwrap();
    assert_eq!(archived.changed_category_ids, [category.id, child.id]);
    let replay = service
        .archive_subtree(storage, category.id, admin.clone())
        .await
        .unwrap();
    assert_eq!(replay.archived_at, archived.archived_at);
    assert!(replay.changed_category_ids.is_empty());

    for slug in ["general", "discussion", "help-center", "child"] {
        assert!(matches!(
            routes.resolve(storage, "en", slug, None).await,
            Err(ForumError::CategoryRouteNotFound)
        ));
    }
    let other_route = routes
        .resolve(other_storage, "en", "general", None)
        .await
        .unwrap();
    assert_eq!(
        other_route.disposition,
        ForumCategoryRouteDisposition::Canonical
    );
    assert_eq!(other_route.canonical.category_id, other.id);

    let restored = service
        .restore_subtree(storage, category.id, admin.clone())
        .await
        .unwrap();
    assert_eq!(restored.changed_category_ids, [category.id, child.id]);
    let replay = service
        .restore_subtree(storage, category.id, admin)
        .await
        .unwrap();
    assert!(replay.changed_category_ids.is_empty());
    let alias = routes
        .resolve(storage, "en", "general", None)
        .await
        .unwrap();
    assert_eq!(alias.disposition, ForumCategoryRouteDisposition::Redirect);
    assert_eq!(alias.canonical.path, "/en/forum/c/help-center");
}
