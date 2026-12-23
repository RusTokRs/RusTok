#![cfg(feature = "mod-product")]

use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_distribution::in_process_product_taxonomy_port;
use rustok_outbox::SysEventsMigration;
use rustok_product::services::{
    CatalogCategoryKind, CategoryTranslationInput, CreateCatalogCategoryInput,
    ProductCatalogSchemaService,
};
use rustok_product::{CommerceError, ports::ProductTaxonomyCategoryTranslationInput};
use rustok_taxonomy::{
    SyncModuleCategoryInput, TaxonomyModule, TaxonomyOwnerCategoryReader, TaxonomyScopeType,
    TaxonomyService, TaxonomyTermKind, sync_module_category_in_tx,
};
use rustok_test_utils::db::setup_test_db;
use rustok_test_utils::mock_transactional_event_bus;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, FromQueryResult, Statement,
    TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(FromQueryResult)]
struct TableInfoRow {
    name: String,
}

#[derive(FromQueryResult)]
struct CountRow {
    count: i64,
}

async fn setup_database() -> TestResult<DatabaseConnection> {
    let url = format!(
        "sqlite:file:product_category_taxonomy_same_id_cutover_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    db.execute_unprepared(
        "CREATE TABLE tenants (\
            id TEXT NOT NULL PRIMARY KEY\
        ); \
        CREATE TABLE users (\
            id TEXT NOT NULL PRIMARY KEY, \
            tenant_id TEXT NOT NULL, \
            UNIQUE (tenant_id, id)\
        );",
    )
    .await?;

    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await?;
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await?;
    }

    // Canonical target schema for Product category storage without legacy/mirror columns or bindings.
    db.execute_unprepared(
        r#"
        CREATE TABLE catalog_categories (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            code TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'structural',
            path TEXT NOT NULL,
            level INTEGER NOT NULL DEFAULT 0,
            is_active INTEGER NOT NULL DEFAULT 1,
            rule_config TEXT NOT NULL DEFAULT '{}',
            metadata TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            deleted_at TEXT NULL
        );

        CREATE TABLE catalog_category_seo_translations (
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            meta_title TEXT NULL,
            meta_description TEXT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, category_id, locale)
        );

        CREATE TABLE category_attribute_schema_assignments (
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            schema_id TEXT NULL,
            mode TEXT NOT NULL DEFAULT 'inherit',
            snapshot TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, category_id)
        );

        CREATE TABLE category_attribute_groups (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            code TEXT NOT NULL,
            inherited_from_group_id TEXT NULL,
            position INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE category_attribute_group_translations (
            id TEXT PRIMARY KEY NOT NULL,
            group_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            label TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE category_attributes (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            group_id TEXT NULL,
            binding_kind TEXT NOT NULL DEFAULT 'direct',
            is_required INTEGER NULL,
            is_disabled INTEGER NOT NULL DEFAULT 0,
            position INTEGER NULL,
            visibility_overrides TEXT NOT NULL DEFAULT '{}',
            validation_overrides TEXT NOT NULL DEFAULT '{}',
            variant_axis_policy TEXT NOT NULL DEFAULT 'forbidden',
            default_variant_axis INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE product_attribute_schemas (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            code TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            archived_at TEXT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE product_attribute_schema_attributes (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            schema_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            group_id TEXT NULL,
            is_required INTEGER NULL,
            is_disabled INTEGER NOT NULL DEFAULT 0,
            position INTEGER NULL,
            visibility_overrides TEXT NOT NULL DEFAULT '{}',
            validation_overrides TEXT NOT NULL DEFAULT '{}',
            variant_axis_policy TEXT NOT NULL DEFAULT 'forbidden',
            default_variant_axis INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE product_attribute_schema_groups (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            schema_id TEXT NOT NULL,
            code TEXT NOT NULL,
            position INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE product_attribute_schema_group_translations (
            id TEXT PRIMARY KEY NOT NULL,
            group_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            label TEXT NOT NULL
        );
        "#,
    )
    .await?;

    Ok(db)
}

#[tokio::test]
async fn product_tag_reuse_preserves_owner_identity_across_commits() -> TestResult<()> {
    let db = setup_database().await?;
    let tenant = Uuid::new_v4();
    let port = in_process_product_taxonomy_port(db.clone());
    let txn = db.begin().await?;
    let first = port
        .ensure_product_tags_in_tx(&txn, tenant, "en", &["Outdoor Gear".into()])
        .await?;
    assert_eq!(first.len(), 1);
    txn.commit().await?;

    let txn = db.begin().await?;
    let repeated = port
        .ensure_product_tags_in_tx(
            &txn,
            tenant,
            "en",
            &[" Outdoor Gear ".into(), "Outdoor Gear".into()],
        )
        .await?;
    assert_eq!(repeated, first);
    let names = port
        .resolve_term_names_in_tx(&txn, tenant, &repeated, "fr", Some("en"))
        .await?;
    assert_eq!(
        names.get(&first[0]).map(String::as_str),
        Some("Outdoor Gear")
    );
    txn.commit().await?;
    Ok(())
}

#[tokio::test]
async fn product_tag_insert_failure_rolls_back_the_new_taxonomy_term() -> TestResult<()> {
    use rustok_product::{
        dto::UpdateProductInput,
        entities::{product, product_tag, product_translation},
        services::CatalogService,
    };
    use rustok_taxonomy::entities::taxonomy_term;
    use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Schema, Set};

    let db = setup_database().await?;
    let manager = SchemaManager::new(&db);
    let schema = Schema::new(db.get_database_backend());
    manager
        .create_table(schema.create_table_from_entity(product::Entity))
        .await?;
    manager
        .create_table(schema.create_table_from_entity(product_translation::Entity))
        .await?;
    manager
        .create_table(schema.create_table_from_entity(product_tag::Entity))
        .await?;

    let tenant = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    let now = chrono::Utc::now();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant.into()],
    ))
    .await?;
    product::ActiveModel {
        id: Set(product_id),
        tenant_id: Set(tenant),
        status: Set(product::ProductStatus::Draft),
        metadata: Set(serde_json::json!({})),
        revision: Set(1),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
        ..Default::default()
    }
    .insert(&db)
    .await?;

    let port = in_process_product_taxonomy_port(db.clone());
    let txn = db.begin().await?;
    let existing = port
        .ensure_product_tags_in_tx(&txn, tenant, "en", &["Existing".into()])
        .await?;
    assert_eq!(existing.len(), 1);
    product_tag::ActiveModel {
        product_id: Set(product_id),
        term_id: Set(existing[0]),
        tenant_id: Set(tenant),
        created_at: Set(now.into()),
    }
    .insert(&txn)
    .await?;
    txn.commit().await?;

    // Distinguish a real failure after Taxonomy wrote from any earlier refusal.
    db.execute_unprepared(
        "CREATE TRIGGER reject_product_tag BEFORE INSERT ON product_tags BEGIN
            SELECT CASE WHEN EXISTS (
                SELECT 1 FROM taxonomy_terms
                WHERE id = NEW.term_id AND tenant_id = NEW.tenant_id
                  AND scope_value = 'product' AND canonical_key = 'rolled-back'
            )
            THEN RAISE(ABORT, 'fixture rejected Product tag after Taxonomy insert')
            ELSE RAISE(ABORT, 'fixture did not observe the new Taxonomy term')
            END;
        END;",
    )
    .await?;

    let catalog =
        CatalogService::new(db.clone(), mock_transactional_event_bus()).with_taxonomy_port(port);
    let error = catalog
        .update_product(
            tenant,
            Uuid::new_v4(),
            product_id,
            UpdateProductInput {
                expected_revision: Some(1),
                tags: Some(vec!["Rolled Back".into()]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&error, CommerceError::Database(db_error) if db_error.to_string().contains("fixture rejected Product tag after Taxonomy insert")),
        "{error:?}"
    );

    let current = product::Entity::find_by_id(product_id)
        .one(&db)
        .await?
        .expect("draft remains");
    assert_eq!(current.revision, 1);
    let links = product_tag::Entity::find()
        .filter(product_tag::Column::TenantId.eq(tenant))
        .filter(product_tag::Column::ProductId.eq(product_id))
        .all(&db)
        .await?;
    assert_eq!(
        links.iter().map(|link| link.term_id).collect::<Vec<_>>(),
        existing
    );
    let terms = taxonomy_term::Entity::find()
        .filter(taxonomy_term::Column::TenantId.eq(tenant))
        .filter(taxonomy_term::Column::ScopeValue.eq("product"))
        .all(&db)
        .await?;
    assert_eq!(
        terms.iter().map(|term| term.id).collect::<Vec<_>>(),
        existing
    );
    Ok(())
}

#[tokio::test]
async fn product_category_schema_and_service_use_canonical_same_id_taxonomy() -> TestResult<()> {
    let db = setup_database().await?;
    let tenant_id = Uuid::new_v4();

    // 1. Verify that the transitional binding table does NOT exist in the database.
    let binding_table_count = CountRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT COUNT(*) AS count FROM sqlite_master WHERE type = 'table' AND name = 'product_catalog_category_taxonomy_bindings'",
        vec![],
    ))
    .one(&db)
    .await?
    .expect("count row")
    .count;
    assert_eq!(
        binding_table_count, 0,
        "product_catalog_category_taxonomy_bindings table must be completely dropped"
    );

    // 2. Verify that catalog_categories columns omit parent_id, slug, and position.
    let columns = TableInfoRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT name FROM pragma_table_info('catalog_categories')",
        vec![],
    ))
    .all(&db)
    .await?
    .into_iter()
    .map(|r| r.name)
    .collect::<Vec<_>>();

    assert!(columns.contains(&"id".to_string()));
    assert!(columns.contains(&"tenant_id".to_string()));
    assert!(columns.contains(&"code".to_string()));
    assert!(columns.contains(&"kind".to_string()));
    assert!(columns.contains(&"path".to_string()));
    assert!(columns.contains(&"level".to_string()));
    assert!(
        !columns.contains(&"parent_id".to_string()),
        "parent_id must be removed from catalog_categories"
    );
    assert!(
        !columns.contains(&"slug".to_string()),
        "slug must be removed from catalog_categories"
    );
    assert!(
        !columns.contains(&"position".to_string()),
        "position must be removed from catalog_categories"
    );

    // 3. Create parent and child categories using ProductCatalogSchemaService.
    let event_bus = mock_transactional_event_bus();
    let service = ProductCatalogSchemaService::new(db.clone(), event_bus)
        .with_taxonomy_port(in_process_product_taxonomy_port(db.clone()));
    let actor_id = Uuid::new_v4();

    let parent_input = CreateCatalogCategoryInput {
        code: "apparel".to_string(),
        slug: "apparel".to_string(),
        kind: CatalogCategoryKind::Structural,
        parent_id: None,
        position: 0,
        rule_config: serde_json::json!({}),
        metadata: serde_json::json!({}),
        translations: vec![CategoryTranslationInput {
            locale: "en".to_string(),
            name: "Apparel".to_string(),
            description: Some("Apparel root category".to_string()),
            meta_title: Some("Apparel SEO".to_string()),
            meta_description: Some("Apparel SEO description".to_string()),
        }],
    };

    // SQLite has no supported localized SEO owner writer. A nonblank SEO
    // request must fail atomically, not silently lose the supplied text.
    assert!(matches!(
        service
            .create_category(tenant_id, actor_id, parent_input.clone())
            .await,
        Err(CommerceError::Validation(_))
    ));
    assert!(service.list_categories(tenant_id, "en").await?.is_empty());
    let mut parent_input = parent_input;
    parent_input.translations[0].meta_title = None;
    parent_input.translations[0].meta_description = None;
    let parent = service
        .create_category(tenant_id, actor_id, parent_input)
        .await?;

    let child_input = CreateCatalogCategoryInput {
        code: "shirts".to_string(),
        slug: "shirts".to_string(),
        kind: CatalogCategoryKind::Structural,
        parent_id: Some(parent.id),
        position: 0,
        rule_config: serde_json::json!({}),
        metadata: serde_json::json!({}),
        translations: vec![CategoryTranslationInput {
            locale: "en".to_string(),
            name: "Shirts".to_string(),
            description: Some("Shirts subcategory".to_string()),
            meta_title: None,
            meta_description: None,
        }],
    };

    let child = service
        .create_category(tenant_id, actor_id, child_input)
        .await?;

    // 4. Assert Same-ID: taxonomy_terms contains entries where id matches category id directly.
    let parent_term_count = CountRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT COUNT(*) AS count FROM taxonomy_terms WHERE id = $1 AND tenant_id = $2 AND scope_type = 'module' AND scope_value = 'product'",
        vec![parent.id.into(), tenant_id.into()],
    ))
    .one(&db)
    .await?
    .expect("count row")
    .count;
    assert_eq!(
        parent_term_count, 1,
        "parent category must have direct Same-ID in taxonomy_terms"
    );

    let child_term_count = CountRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        "SELECT COUNT(*) AS count FROM taxonomy_terms WHERE id = $1 AND tenant_id = $2 AND scope_type = 'module' AND scope_value = 'product'",
        vec![child.id.into(), tenant_id.into()],
    ))
    .one(&db)
    .await?
    .expect("count row")
    .count;
    assert_eq!(
        child_term_count, 1,
        "child category must have direct Same-ID in taxonomy_terms"
    );

    // 5. Verify list_categories reads from Taxonomy projections using Same-ID.
    let categories = service.list_categories(tenant_id, "en").await?;
    assert_eq!(categories.len(), 2);

    let listed_parent = categories
        .iter()
        .find(|c| c.id == parent.id)
        .expect("parent found");
    assert_eq!(listed_parent.name, "Apparel");
    assert_eq!(listed_parent.slug, "apparel");
    assert_eq!(listed_parent.parent_id, None);

    let listed_child = categories
        .iter()
        .find(|c| c.id == child.id)
        .expect("child found");
    assert_eq!(listed_child.name, "Shirts");
    assert_eq!(listed_child.slug, "shirts");
    assert_eq!(listed_child.parent_id, Some(parent.id));

    // 6. Verify effective forms load hierarchy from Taxonomy owner parent map.
    let labels = service
        .load_effective_form_group_labels(tenant_id, child.id, "en")
        .await?;
    assert!(labels.is_empty()); // Ancestor chain traversed without error

    let effective_form = service
        .load_effective_form_for_category(tenant_id, child.id, &[])
        .await?;
    assert_eq!(effective_form.category_id, child.id);

    // Missing placement is corrupt owner state, not a root category. Check
    // both connection variants, including an uncommitted deletion.
    let port = in_process_product_taxonomy_port(db.clone());
    let txn = db.begin().await?;
    txn.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "DELETE FROM taxonomy_category_hierarchy WHERE tenant_id = $1 AND term_id = $2",
        vec![tenant_id.into(), child.id.into()],
    ))
    .await?;
    let selected = [child.id];
    let in_tx = port
        .load_scoped_categories(
            rustok_product::ports::TaxonomyConnection::Transaction(&txn),
            tenant_id,
            Some(&selected),
            "en",
            None,
        )
        .await;
    assert!(matches!(
        in_tx,
        Err(CommerceError::Core(rustok_core::error::Error::Internal(_)))
    ));
    txn.commit().await?;
    let from_pool = service.list_categories(tenant_id, "en").await;
    assert!(matches!(
        from_pool,
        Err(CommerceError::Core(rustok_core::error::Error::Internal(_)))
    ));

    Ok(())
}

#[tokio::test]
async fn category_child_creation_is_independent_of_directory_limit() -> TestResult<()> {
    let db = setup_database().await?;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let service = ProductCatalogSchemaService::new(db.clone(), mock_transactional_event_bus())
        .with_taxonomy_port(in_process_product_taxonomy_port(db.clone()));

    let input = |slug: &str, parent_id| CreateCatalogCategoryInput {
        code: slug.to_owned(),
        slug: slug.to_owned(),
        kind: CatalogCategoryKind::Structural,
        parent_id,
        position: 0,
        rule_config: serde_json::json!({}),
        metadata: serde_json::json!({}),
        translations: vec![CategoryTranslationInput {
            locale: "en".to_owned(),
            name: slug.to_owned(),
            description: None,
            meta_title: None,
            meta_description: None,
        }],
    };
    let root = service
        .create_category(tenant_id, actor_id, input("root", None))
        .await?;
    let middle = service
        .create_category(tenant_id, actor_id, input("middle", Some(root.id)))
        .await?;

    // Unrelated Product directory fixtures intentionally have no Taxonomy owners.
    // The selected ancestry is complete; neither the list cap nor unrelated
    // owner corruption may be consulted by the targeted parent-path read.
    let txn = db.begin().await?;
    for index in 0..1000 {
        let code = format!("unrelated-{index}");
        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            "INSERT INTO catalog_categories (id, tenant_id, code, path) VALUES ($1, $2, $3, $4)",
            vec![
                Uuid::new_v4().into(),
                tenant_id.into(),
                code.clone().into(),
                code.into(),
            ],
        ))
        .await?;
    }
    txn.commit().await?;
    assert!(matches!(
        service.list_categories(tenant_id, "en").await,
        Err(CommerceError::Validation(_))
    ));

    let child = service
        .create_category(tenant_id, actor_id, input("child", Some(middle.id)))
        .await?;
    assert_eq!(child.path, "root/middle/child");
    assert!(matches!(
        service
            .create_category(tenant_id, actor_id, input("missing", Some(Uuid::new_v4())))
            .await,
        Err(CommerceError::Validation(_))
    ));
    Ok(())
}

#[tokio::test]
async fn product_category_move_uses_owner_revision_and_destination_sibling_snapshot()
-> TestResult<()> {
    use rustok_product::services::MoveCatalogCategoryInput;
    let db = setup_database().await?;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let service = ProductCatalogSchemaService::new(db.clone(), mock_transactional_event_bus())
        .with_taxonomy_port(in_process_product_taxonomy_port(db.clone()));
    let input = |slug: &str, parent_id, position| CreateCatalogCategoryInput {
        code: slug.to_owned(),
        slug: slug.to_owned(),
        kind: CatalogCategoryKind::Structural,
        parent_id,
        position,
        rule_config: serde_json::json!({}),
        metadata: serde_json::json!({}),
        translations: vec![CategoryTranslationInput {
            locale: "en".to_owned(),
            name: slug.to_owned(),
            description: None,
            meta_title: None,
            meta_description: None,
        }],
    };
    let first = service
        .create_category(tenant_id, actor_id, input("first", None, 0))
        .await?;
    let second = service
        .create_category(tenant_id, actor_id, input("second", None, 1))
        .await?;
    let child = service
        .create_category(tenant_id, actor_id, input("child", Some(first.id), 0))
        .await?;
    let destination_first = service
        .create_category(
            tenant_id,
            actor_id,
            input("destination-first", Some(second.id), 0),
        )
        .await?;

    let stale_snapshot = service
        .category_move_snapshot(tenant_id, child.id, Some(Some(second.id)))
        .await?;
    assert_eq!(
        stale_snapshot.destination_sibling_ids,
        vec![destination_first.id]
    );
    let destination_second = service
        .create_category(
            tenant_id,
            actor_id,
            input("destination-second", Some(second.id), 1),
        )
        .await?;
    let stale_request = MoveCatalogCategoryInput {
        category_id: child.id,
        expected_parent_id: Some(first.id),
        expected_position: 0,
        expected_owner_revision: stale_snapshot.owner_revision,
        expected_destination_parent_id: Some(second.id),
        expected_destination_sibling_ids: stale_snapshot.destination_sibling_ids.clone(),
        parent_id: Some(second.id),
        position: 1,
    };
    assert!(
        matches!(
            service
                .move_category(tenant_id, actor_id, stale_request.clone())
                .await,
            Err(CommerceError::Conflict(_)),
        ),
        "a changed destination sibling set must invalidate the old snapshot"
    );

    let snapshot = service
        .category_move_snapshot(tenant_id, child.id, Some(Some(second.id)))
        .await?;
    assert_eq!(
        snapshot.destination_sibling_ids,
        vec![destination_first.id, destination_second.id]
    );
    let destination_second_before = service
        .category_copy(tenant_id, destination_second.id, "en")
        .await?;
    let request = MoveCatalogCategoryInput {
        category_id: child.id,
        expected_parent_id: snapshot.parent_id,
        expected_position: snapshot.position,
        expected_owner_revision: snapshot.owner_revision,
        expected_destination_parent_id: snapshot.destination_parent_id,
        expected_destination_sibling_ids: snapshot.destination_sibling_ids.clone(),
        parent_id: Some(second.id),
        position: 1,
    };
    let moved = service
        .move_category(tenant_id, actor_id, request.clone())
        .await?;
    assert_eq!(moved.parent_id, Some(second.id));
    assert_eq!(moved.position, 1);
    let after_move = service
        .category_move_snapshot(tenant_id, child.id, Some(Some(second.id)))
        .await?;
    assert_eq!(after_move.owner_revision, snapshot.owner_revision + 1);
    assert_eq!(
        after_move.destination_sibling_ids,
        vec![destination_first.id, destination_second.id]
    );
    let destination_second_after = service
        .category_copy(tenant_id, destination_second.id, "en")
        .await?;
    assert_eq!(
        destination_second_after.owner_revision,
        destination_second_before.owner_revision + 1,
        "a sibling whose position changes must advance its owner revision",
    );

    // Move back to the original parent and position. The old placement now matches again,
    // but its original owner revision must remain stale (ABA protection).
    let back_snapshot = service
        .category_move_snapshot(tenant_id, child.id, Some(Some(first.id)))
        .await?;
    let back_request = MoveCatalogCategoryInput {
        category_id: child.id,
        expected_parent_id: Some(second.id),
        expected_position: 1,
        expected_owner_revision: back_snapshot.owner_revision,
        expected_destination_parent_id: Some(first.id),
        expected_destination_sibling_ids: back_snapshot.destination_sibling_ids.clone(),
        parent_id: Some(first.id),
        position: 0,
    };
    let back = service
        .move_category(tenant_id, actor_id, back_request)
        .await?;
    assert_eq!(back.parent_id, Some(first.id));
    assert_eq!(back.position, 0);
    assert_eq!(service.category_placement(tenant_id, child.id).await?, back);
    assert!(
        matches!(
            service.move_category(tenant_id, actor_id, request).await,
            Err(CommerceError::Conflict(_)),
        ),
        "a move away and back must not validate an old owner revision"
    );

    let cycle_snapshot = service
        .category_move_snapshot(tenant_id, first.id, Some(Some(child.id)))
        .await?;
    let cycle = MoveCatalogCategoryInput {
        category_id: first.id,
        expected_parent_id: None,
        expected_position: 0,
        expected_owner_revision: cycle_snapshot.owner_revision,
        expected_destination_parent_id: Some(child.id),
        expected_destination_sibling_ids: cycle_snapshot.destination_sibling_ids,
        parent_id: Some(child.id),
        position: 0,
    };
    assert!(matches!(
        service.move_category(tenant_id, actor_id, cycle).await,
        Err(CommerceError::Validation(_)),
    ));
    assert_eq!(
        service
            .category_placement(tenant_id, second.id)
            .await?
            .parent_id,
        None
    );
    let listed = service.list_categories(tenant_id, "en").await?;
    assert_eq!(
        listed.iter().find(|c| c.id == child.id).unwrap().path,
        "first/child"
    );
    Ok(())
}

#[tokio::test]
async fn product_category_edit_uses_exact_locale_revision_and_preserves_placement() -> TestResult<()>
{
    use rustok_product::services::UpdateCatalogCategoryCopyInput;
    let db = setup_database().await?;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let service = ProductCatalogSchemaService::new(db.clone(), mock_transactional_event_bus())
        .with_taxonomy_port(in_process_product_taxonomy_port(db.clone()));
    let input = |slug: &str, parent_id| CreateCatalogCategoryInput {
        code: slug.to_owned(),
        slug: slug.to_owned(),
        kind: CatalogCategoryKind::Structural,
        parent_id,
        position: 0,
        rule_config: serde_json::json!({}),
        metadata: serde_json::json!({}),
        translations: vec![CategoryTranslationInput {
            locale: "en".to_owned(),
            name: slug.to_owned(),
            description: Some("Original".to_owned()),
            meta_title: None,
            meta_description: None,
        }],
    };
    let root = service
        .create_category(tenant_id, actor_id, input("root", None))
        .await?;
    let child = service
        .create_category(tenant_id, actor_id, input("shoes", Some(root.id)))
        .await?;
    let before = service.category_copy(tenant_id, child.id, "en").await?;
    let absent = service.category_copy(tenant_id, child.id, "de").await?;
    assert!(absent.copy.is_none());
    let request = UpdateCatalogCategoryCopyInput {
        category_id: child.id,
        locale: "en".into(),
        expected_owner_revision: before.owner_revision,
        name: "Footwear".into(),
        slug: "footwear".into(),
        description: None,
    };
    let saved = service
        .update_category_copy(tenant_id, actor_id, request.clone())
        .await?;
    assert!(saved.owner_revision > before.owner_revision);
    assert_eq!(saved.copy.as_ref().unwrap().description, None);
    assert!(matches!(
        service
            .update_category_copy(tenant_id, actor_id, request)
            .await,
        Err(CommerceError::Conflict(_))
    ));
    let german = service
        .update_category_copy(
            tenant_id,
            actor_id,
            UpdateCatalogCategoryCopyInput {
                category_id: child.id,
                locale: "de".into(),
                expected_owner_revision: saved.owner_revision,
                name: "Schuhe".into(),
                slug: "schuhe".into(),
                description: None,
            },
        )
        .await?;
    assert_eq!(german.copy.unwrap().name, "Schuhe");
    assert_eq!(
        service.category_copy(tenant_id, child.id, "en").await?.copy,
        saved.copy
    );
    assert_eq!(
        service
            .category_placement(tenant_id, child.id)
            .await?
            .parent_id,
        Some(root.id)
    );
    let route = TaxonomyService::new(db)
        .resolve_term_route_for_module(
            tenant_id,
            TaxonomyTermKind::Category,
            "product",
            "en",
            None,
            "shoes",
        )
        .await?
        .expect("historical route");
    assert_eq!(route.term_id, child.id);
    assert!(route.alias_id.is_some());
    Ok(())
}

#[tokio::test]
async fn product_category_copy_preserves_taxonomy_presentation_and_routes() {
    let db = setup_test_db().await;
    let manager = SchemaManager::new(&db);
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    let tenant_id = Uuid::new_v4();
    let category_id = Uuid::new_v4();
    let canonical_key = format!("product-category-{category_id}");
    let initial = SyncModuleCategoryInput {
        category_id,
        module_scope: "product".into(),
        canonical_key: canonical_key.clone(),
        locale: "en".into(),
        name: "Shoes".into(),
        slug: "shoes".into(),
        aliases: vec!["boots".into()],
        description: Some("Shoes description".into()),
        parent_id: None,
        position: 0,
        icon_key: Some("headphones".into()),
        color: Some("#123456".into()),
    };
    let txn = db.begin().await.unwrap();
    sync_module_category_in_tx(&txn, tenant_id, initial)
        .await
        .unwrap();
    txn.commit().await.unwrap();

    let service = TaxonomyService::new(db.clone());
    let security = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let before = service
        .get_category_presentation(tenant_id, security.clone(), category_id)
        .await
        .unwrap();
    let port = in_process_product_taxonomy_port(db.clone());
    let input = ProductTaxonomyCategoryTranslationInput {
        category_id,
        module_scope: "product".into(),
        canonical_key,
        locale: "en".into(),
        name: "Footwear".into(),
        slug: "footwear".into(),
        aliases: vec![],
        description: None,
        parent_id: None,
        position: 0,
    };
    let txn = db.begin().await.unwrap();
    port.sync_category_translation_in_tx(&txn, tenant_id, input.clone())
        .await
        .unwrap();
    txn.commit().await.unwrap();

    let txn = db.begin().await.unwrap();
    let reclaim = port
        .sync_category_translation_in_tx(
            &txn,
            tenant_id,
            ProductTaxonomyCategoryTranslationInput {
                slug: "shoes".into(),
                ..input
            },
        )
        .await;
    assert!(matches!(reclaim, Err(CommerceError::Conflict(_))));
    txn.rollback().await.unwrap();

    let after = service
        .get_category_presentation(tenant_id, security, category_id)
        .await
        .unwrap();
    assert_eq!(after, before);
    for (slug, is_alias) in [("boots", true), ("footwear", false), ("shoes", true)] {
        let route = service
            .resolve_term_route_for_module(
                tenant_id,
                TaxonomyTermKind::Category,
                "product",
                "en",
                None,
                slug,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(route.term_id, category_id);
        assert_eq!(route.alias_id.is_some(), is_alias);
    }
    let categories = TaxonomyOwnerCategoryReader::new(db)
        .load_scoped_categories(
            tenant_id,
            TaxonomyScopeType::Module,
            Some("product"),
            Some(&[category_id]),
            "en",
            None,
        )
        .await
        .unwrap();
    assert_eq!(categories.len(), 1);
    assert_eq!(categories[0].slug, "footwear");
    assert_eq!(categories[0].name, "Footwear");
}

#[tokio::test]
async fn category_thumbnail_admin_needs_the_live_structural_product_row() -> TestResult<()> {
    use rustok_api::PortErrorKind;
    use rustok_product::category_image_admin::{CategoryImageScope, CategoryImageWrite};

    let db = setup_database().await?;
    let port = in_process_product_taxonomy_port(db.clone());
    let tenant_id = Uuid::new_v4();
    let category_id = Uuid::new_v4();
    let scope = || CategoryImageScope {
        tenant_id,
        security: SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4())),
        media: None,
    };
    let txn = db.begin().await?;
    sync_module_category_in_tx(
        &txn,
        tenant_id,
        SyncModuleCategoryInput {
            category_id,
            module_scope: "product".into(),
            canonical_key: format!("product-category-{category_id}"),
            locale: "en".into(),
            name: "Cameras".into(),
            slug: "cameras".into(),
            aliases: Vec::new(),
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await?;
    txn.commit().await?;

    assert_eq!(
        port.read_category_image(scope(), category_id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO catalog_categories (id, tenant_id, code, path) VALUES ($1, $2, 'cameras', 'cameras')",
        vec![category_id.into(), tenant_id.into()],
    )).await?;
    let loaded = port.read_category_image(scope(), category_id).await?;
    assert_eq!(loaded.category_id, category_id);
    assert_eq!(loaded.revision, 0);

    // The mounted public port must reach the same native Taxonomy owner without
    // a second factory, and preserve the exact CAS and live Product identity gate.
    use rustok_api::module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicySelectionSource,
        ModuleEffectivePolicyView, SharedModuleEffectivePolicyReader,
    };
    use rustok_product_ports::{CategoryImageAdminContext, ProductCategoryImageAdminPort};
    use std::sync::Arc;
    struct Policy;
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for Policy {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            Ok(ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions: ["product", "taxonomy"]
                    .into_iter()
                    .map(|slug| ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: true,
                        selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                        policy_revision: "fixture".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }
    let events = mock_transactional_event_bus();
    let read = rustok_product::ProductCatalogReadRuntime::in_process_with_collaborators(
        db.clone(),
        events.clone(),
        None,
        None,
        Some(port.clone()),
    );
    let command = rustok_product::ProductCatalogCommandRuntime::in_process_with_collaborators(
        db.clone(),
        events,
        None,
        None,
        Some(port.clone()),
    );
    let host = rustok_api::HostRuntimeContext::new(db.clone())
        .with_shared_value(Some(read.read_port()))
        .with_shared_value(read)
        .with_shared_value(command)
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Policy)));
    let host = rustok_product::category_image_admin::attach_product_category_image_admin_port(host);
    let public = host
        .shared_get::<Option<Arc<dyn ProductCategoryImageAdminPort>>>()
        .flatten()
        .expect("selected category image administration capability");
    let actor_id = Uuid::new_v4();
    let context = CategoryImageAdminContext {
        tenant_id,
        authenticated_tenant_id: tenant_id,
        actor_id,
        grant_type: "direct".into(),
        client_id: None,
        session_id: Uuid::new_v4(),
        locale: "en".into(),
        permissions: SecurityContext::new(UserRole::Admin, Some(actor_id))
            .permissions()
            .iter()
            .copied()
            .collect(),
    };
    assert_eq!(
        public
            .read_category_image(context.clone(), category_id)
            .await?,
        loaded
    );

    let clear = CategoryImageWrite {
        expected_revision: loaded.revision,
        image_media_id: None,
    };
    let saved = port
        .write_category_image(scope(), category_id, clear)
        .await?;
    assert_eq!(saved, loaded);
    assert_eq!(
        public
            .write_category_image(context.clone(), category_id, clear)
            .await?,
        loaded
    );
    let stale = CategoryImageWrite {
        expected_revision: 1,
        ..clear
    };
    assert_eq!(
        port.write_category_image(scope(), category_id, stale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        public
            .write_category_image(context.clone(), category_id, stale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE catalog_categories SET deleted_at = CURRENT_TIMESTAMP WHERE tenant_id = $1 AND id = $2",
        vec![tenant_id.into(), category_id.into()],
    )).await?;
    assert_eq!(
        port.write_category_image(scope(), category_id, clear)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    assert_eq!(
        public
            .write_category_image(context, category_id, clear)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );

    Ok(())
}
