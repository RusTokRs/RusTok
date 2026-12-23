use rustok_product_bundles::dto::{
    BundleFilter, BundleItemInput, BundleTranslationInput, BundleTranslationUpdateInput,
    CreateBundleInput, UpdateBundleInput,
};
use rustok_product_bundles::error::BundleError;
use rustok_product_bundles::ports::BundlePort;
use rustok_product_bundles::services::BundleService;
use sea_orm::prelude::Decimal;
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

async fn setup_test_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("Failed to connect to in-memory sqlite");

    db.execute_unprepared("PRAGMA foreign_keys = ON;")
        .await
        .expect("SQLite foreign-key enforcement must be enabled");
    db.execute_unprepared(
        r#"
CREATE TABLE products (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    UNIQUE (tenant_id, id)
);

CREATE TABLE product_variants (
    id TEXT PRIMARY KEY,
    product_id TEXT NOT NULL,
    tenant_id TEXT NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, product_id, id),
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES products (tenant_id, id)
        ON DELETE CASCADE
);

CREATE TABLE product_bundles (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    bundle_product_id TEXT,
    slug TEXT NOT NULL,
    bundle_type TEXT NOT NULL DEFAULT 'fixed',
    status TEXT NOT NULL DEFAULT 'active',
    discount_type TEXT NOT NULL DEFAULT 'none',
    discount_value REAL NOT NULL DEFAULT 0,
    metadata TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (tenant_id, slug),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, bundle_product_id),
    FOREIGN KEY (tenant_id, bundle_product_id)
        REFERENCES products (tenant_id, id)
        ON DELETE CASCADE,
    CHECK (bundle_type IN ('fixed', 'flexible')),
    CHECK (status IN ('draft', 'active', 'archived')),
    CHECK (discount_type IN ('none', 'percentage', 'fixed_amount')),
    CHECK (
        discount_value >= 0
        AND (discount_type <> 'none' OR discount_value = 0)
        AND (discount_type <> 'percentage' OR discount_value <= 100)
    )
);

CREATE TABLE product_bundle_translations (
    id TEXT PRIMARY KEY,
    bundle_id TEXT NOT NULL REFERENCES product_bundles(id) ON DELETE CASCADE,
    locale TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (bundle_id, locale)
);

CREATE TABLE product_bundle_items (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    bundle_id TEXT NOT NULL,
    product_id TEXT NOT NULL,
    variant_id TEXT,
    quantity INTEGER NOT NULL DEFAULT 1,
    is_optional INTEGER NOT NULL DEFAULT 0,
    discount_rate REAL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    FOREIGN KEY (tenant_id, bundle_id)
        REFERENCES product_bundles (tenant_id, id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES products (tenant_id, id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, product_id, variant_id)
        REFERENCES product_variants (tenant_id, product_id, id)
        ON DELETE CASCADE,
    UNIQUE (tenant_id, bundle_id, position),
    CHECK (quantity >= 1),
    CHECK (position >= 0),
    CHECK (discount_rate IS NULL OR (discount_rate >= 0 AND discount_rate <= 1))
);
"#,
    )
    .await
    .expect("Failed to create bundle tables");

    db
}

async fn insert_test_product(db: &DatabaseConnection, tenant_id: Uuid, product_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO products (tenant_id, id) VALUES (?1, ?2)",
        [tenant_id.into(), product_id.into()],
    ))
    .await
    .expect("Failed to insert test product");
}

async fn insert_test_variant(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    product_id: Uuid,
    variant_id: Uuid,
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO product_variants (tenant_id, product_id, id) VALUES (?1, ?2, ?3)",
        [tenant_id.into(), product_id.into(), variant_id.into()],
    ))
    .await
    .expect("Failed to insert test variant");
}

#[tokio::test]
async fn creates_and_queries_bundle_with_translations_and_items() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let product_id_1 = Uuid::new_v4();
    let product_id_2 = Uuid::new_v4();

    insert_test_product(&db, tenant_id, product_id_1).await;
    insert_test_product(&db, tenant_id, product_id_2).await;

    let created = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "starter-kit".to_string(),
                bundle_type: Some("fixed".to_string()),
                status: Some("active".to_string()),
                discount_type: Some("percentage".to_string()),
                discount_value: Some(Decimal::new(15, 0)),
                metadata: None,
                translations: vec![
                    BundleTranslationInput {
                        locale: "en".to_string(),
                        name: "Starter Kit".to_string(),
                        description: Some("Complete starter package".to_string()),
                    },
                    BundleTranslationInput {
                        locale: "ru".to_string(),
                        name: "Стартовый набор".to_string(),
                        description: Some("Полный комплект для новичка".to_string()),
                    },
                ],
                items: vec![
                    BundleItemInput {
                        product_id: product_id_1,
                        variant_id: None,
                        quantity: 1,
                        is_optional: Some(false),
                        discount_rate: None,
                        position: Some(0),
                    },
                    BundleItemInput {
                        product_id: product_id_2,
                        variant_id: None,
                        quantity: 2,
                        is_optional: Some(true),
                        discount_rate: Some(Decimal::new(10, 2)),
                        position: Some(1),
                    },
                ],
            },
        )
        .await
        .expect("Bundle creation failed");

    assert_eq!(created.slug, "starter-kit");
    assert_eq!(created.name, "Starter Kit");
    assert_eq!(created.bundle_type, "fixed");
    assert_eq!(created.translations.len(), 2);
    assert_eq!(created.items.len(), 2);

    // Query in Russian
    let fetched_ru = service
        .get_bundle(tenant_id, created.id, Some("ru"))
        .await
        .expect("Failed to fetch bundle in ru");
    assert_eq!(fetched_ru.name, "Стартовый набор");
    assert_eq!(
        fetched_ru.description.as_deref(),
        Some("Полный комплект для новичка")
    );

    // Accepted legacy locale spellings resolve through the same canonical locale contract as
    // writes; they must not fall back to English merely because separators/case differ.
    let fetched_ru_legacy = service
        .get_bundle(tenant_id, created.id, Some(" RU_ru "))
        .await
        .expect("Failed to fetch bundle using legacy locale spelling");
    assert_eq!(fetched_ru_legacy.name, "Стартовый набор");

    // Query by slug
    let fetched_slug = service
        .get_bundle_by_slug(tenant_id, "starter-kit", Some("en"))
        .await
        .expect("Failed to fetch bundle by slug");
    assert_eq!(fetched_slug.name, "Starter Kit");
}

#[tokio::test]
async fn bundle_listing_bounds_far_pages_and_breaks_creation_time_ties() {
    let db = setup_test_db().await;
    let tenant = Uuid::new_v4();
    let older_id = Uuid::from_u128(1);
    let newer_id = Uuid::from_u128(2);
    for (id, slug) in [(older_id, "one"), (newer_id, "two")] {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO product_bundles (id, tenant_id, slug, created_at, updated_at) VALUES (?1, ?2, ?3, '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00')",
            [id.into(), tenant.into(), slug.into()],
        ))
        .await
        .expect("insert bundles with identical creation timestamps");
    }
    let service = BundleService::new(db).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let beyond = service
        .list_bundles(tenant, BundleFilter::default(), u64::MAX, 20, None)
        .await
        .expect("out-of-range pages must not compute an overflowing offset");
    assert_eq!(
        (beyond.total, beyond.page, beyond.per_page),
        (2, u64::MAX, 20)
    );
    assert!(beyond.items.is_empty());

    for (page, expected) in [(1, newer_id), (2, older_id)] {
        let response = service
            .list_bundles(tenant, BundleFilter::default(), page, 1, None)
            .await
            .expect("stable page");
        assert_eq!(response.total, 2);
        assert_eq!(response.items.len(), 1);
        assert_eq!(response.items[0].id, expected);
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_BUNDLE_TEST_POSTGRES_URL"]
async fn postgres_bundle_list_keeps_composition_on_one_snapshot() {
    run_postgres_bundle_snapshot(BundleRead::List).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_BUNDLE_TEST_POSTGRES_URL"]
async fn postgres_bundle_detail_by_id_keeps_composition_on_one_snapshot() {
    run_postgres_bundle_snapshot(BundleRead::Id).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_BUNDLE_TEST_POSTGRES_URL"]
async fn postgres_bundle_detail_by_slug_keeps_composition_on_one_snapshot() {
    run_postgres_bundle_snapshot(BundleRead::Slug).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_BUNDLE_TEST_POSTGRES_URL"]
async fn postgres_bundle_detail_by_owner_keeps_composition_on_one_snapshot() {
    run_postgres_bundle_snapshot(BundleRead::Owner).await;
}

#[derive(Clone, Copy)]
enum BundleRead {
    List,
    Id,
    Slug,
    Owner,
}

async fn read_snapshot_fixture(
    service: &BundleService,
    read: BundleRead,
    tenant: Uuid,
    bundle: Uuid,
    owner: Uuid,
) -> rustok_product_bundles::dto::BundleDto {
    match read {
        BundleRead::List => {
            let page = service
                .list_bundles(tenant, BundleFilter::default(), 1, 20, Some("en"))
                .await
                .unwrap();
            assert_eq!(page.total, 1);
            page.items.into_iter().next().expect("single bundle")
        }
        BundleRead::Id => service
            .get_bundle(tenant, bundle, Some("en"))
            .await
            .unwrap(),
        BundleRead::Slug => service
            .get_bundle_by_slug(tenant, "snapshot-bundle", Some("en"))
            .await
            .unwrap(),
        BundleRead::Owner => service
            .get_owned_bundle_for_product(tenant, owner, Some("en"))
            .await
            .unwrap()
            .expect("bundle for the owner product"),
    }
}

async fn run_postgres_bundle_snapshot(read: BundleRead) {
    use sea_orm::ConnectOptions;

    let url = std::env::var("RUSTOK_BUNDLE_TEST_POSTGRES_URL").expect("disposable PostgreSQL URL");
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("bundle_read_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();

    let mut options = ConnectOptions::new(url);
    options.set_schema_search_path(&schema).max_connections(5);
    let result = tokio::spawn(assert_postgres_bundle_snapshot(options, read)).await;

    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
    result.expect("isolated PostgreSQL snapshot scenario");
}

async fn assert_postgres_bundle_snapshot(options: sea_orm::ConnectOptions, path: BundleRead) {
    use rustok_product_bundles::migrations::Migrator;
    use sea_orm::TransactionTrait;
    use sea_orm_migration::MigratorTrait;
    use std::time::Duration;

    let db = Database::connect(options).await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE products (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, UNIQUE(tenant_id, id));
         CREATE TABLE product_variants (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, product_id UUID NOT NULL,
            UNIQUE (tenant_id, id), UNIQUE (tenant_id, product_id, id));",
    ).await.unwrap();
    Migrator::up(&db, None)
        .await
        .expect("apply shipped bundle migrations");

    let tenant = Uuid::new_v4();
    let product = Uuid::new_v4();
    let owner = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO products (tenant_id, id) VALUES ($1, $2), ($1, $3)",
        [tenant.into(), product.into(), owner.into()],
    ))
    .await
    .unwrap();
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let created = service
        .create_bundle(
            tenant,
            CreateBundleInput {
                bundle_product_id: Some(owner),
                slug: "snapshot-bundle".into(),
                bundle_type: None,
                status: Some("active".into()),
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![BundleTranslationInput {
                    locale: "en".into(),
                    name: "Original".into(),
                    description: None,
                }],
                items: vec![BundleItemInput {
                    product_id: product,
                    variant_id: None,
                    quantity: 1,
                    is_optional: None,
                    discount_rate: None,
                    position: Some(0),
                }],
            },
        )
        .await
        .unwrap();

    let writer = db.begin().await.unwrap();
    writer
        .execute_unprepared("LOCK TABLE product_bundle_translations IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let bundle_id = created.id;
    let read = tokio::spawn({
        let service = service.clone();
        async move { read_snapshot_fixture(&service, path, tenant, bundle_id, owner).await }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = db
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "SELECT EXISTS (
                    SELECT 1 FROM pg_locks
                    WHERE relation = 'product_bundle_translations'::regclass
                      AND mode = 'AccessShareLock' AND NOT granted
                ) AS waiting",
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get("", "waiting")
                .unwrap();
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the bundle read must finish selecting the base row before waiting on translations");

    for sql in [
        "UPDATE product_bundles SET status = 'archived' WHERE id = $1",
        "UPDATE product_bundle_translations SET name = 'Revised' WHERE bundle_id = $1",
        "UPDATE product_bundle_items SET quantity = 2 WHERE bundle_id = $1",
    ] {
        writer
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                [created.id.into()],
            ))
            .await
            .unwrap();
    }
    writer.commit().await.unwrap();

    let before = tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .expect("the settled writer releases the bundle read")
        .unwrap();
    let after = read_snapshot_fixture(&service, path, tenant, bundle_id, owner).await;
    assert_eq!(
        (
            before.status.as_str(),
            before.name.as_str(),
            before.items[0].quantity
        ),
        ("active", "Original", 1)
    );
    assert_eq!(
        (
            after.status.as_str(),
            after.name.as_str(),
            after.items[0].quantity
        ),
        ("archived", "Revised", 2)
    );
}

#[tokio::test]
async fn rejects_duplicate_slug_within_tenant() {
    let db = setup_test_db().await;
    let service = BundleService::new(db).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();

    service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "summer-combo".to_string(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .expect("First bundle creation should succeed");

    let err = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "summer-combo".to_string(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .expect_err("Duplicate slug must be rejected");

    match err {
        BundleError::SlugAlreadyExists(slug) => assert_eq!(slug, "summer-combo"),
        other => panic!("Expected SlugAlreadyExists, got: {:?}", other),
    }
}

#[tokio::test]
async fn updates_bundle_and_upserts_translations() {
    let db = setup_test_db().await;
    let service = BundleService::new(db).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();

    let created = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "gift-set".to_string(),
                bundle_type: Some("fixed".to_string()),
                status: Some("draft".to_string()),
                discount_type: Some("none".to_string()),
                discount_value: None,
                metadata: None,
                translations: vec![BundleTranslationInput {
                    locale: "en".to_string(),
                    name: "Gift Set".to_string(),
                    description: None,
                }],
                items: vec![],
            },
        )
        .await
        .unwrap();

    let updated = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                status: Some("active".to_string()),
                discount_type: Some("fixed_amount".to_string()),
                discount_value: Some(Decimal::new(50, 0)),
                translations: Some(vec![
                    BundleTranslationUpdateInput {
                        locale: "en".to_string(),
                        name: Some("Holiday Gift Set".to_string()),
                        description: Some(Some("Updated holiday edition".to_string())),
                    },
                    BundleTranslationUpdateInput {
                        locale: "ru".to_string(),
                        name: Some("Праздничный подарок".to_string()),
                        description: Some(None),
                    },
                ]),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.status, "active");
    assert_eq!(updated.discount_type, "fixed_amount");
    assert_eq!(updated.translations.len(), 2);

    let en_trans = updated
        .translations
        .iter()
        .find(|t| t.locale == "en")
        .unwrap();
    assert_eq!(en_trans.name, "Holiday Gift Set");
}

#[tokio::test]
async fn patches_bundle_translation_fields_and_preserves_tri_state_updates() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let owner_product_id = Uuid::new_v4();
    insert_test_product(&db, tenant_id, owner_product_id).await;

    let created = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: Some(owner_product_id),
                slug: "translation-patch".to_owned(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: Some(serde_json::json!({"source": "initial"})),
                translations: vec![BundleTranslationInput {
                    locale: "en".to_owned(),
                    name: "Original name".to_owned(),
                    description: Some("Original description".to_owned()),
                }],
                items: vec![],
            },
        )
        .await
        .expect("create the localized bundle");

    let description_only = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                translations: Some(vec![BundleTranslationUpdateInput {
                    locale: "en".to_owned(),
                    name: None,
                    description: Some(Some("Updated description".to_owned())),
                }]),
                ..Default::default()
            },
        )
        .await
        .expect("description-only update");
    let en = description_only
        .translations
        .iter()
        .find(|translation| translation.locale == "en")
        .expect("English translation");
    assert_eq!(en.name, "Original name");
    assert_eq!(en.description.as_deref(), Some("Updated description"));

    let name_only = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                translations: Some(vec![BundleTranslationUpdateInput {
                    locale: "en".to_owned(),
                    name: Some("Renamed bundle".to_owned()),
                    description: None,
                }]),
                ..Default::default()
            },
        )
        .await
        .expect("name-only update");
    let en = name_only
        .translations
        .iter()
        .find(|translation| translation.locale == "en")
        .expect("English translation");
    assert_eq!(en.name, "Renamed bundle");
    assert_eq!(en.description.as_deref(), Some("Updated description"));

    let cleared_description = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                translations: Some(vec![BundleTranslationUpdateInput {
                    locale: "en".to_owned(),
                    name: None,
                    description: Some(None),
                }]),
                ..Default::default()
            },
        )
        .await
        .expect("explicit description clear");
    let en = cleared_description
        .translations
        .iter()
        .find(|translation| translation.locale == "en")
        .expect("English translation");
    assert_eq!(en.name, "Renamed bundle");
    assert_eq!(en.description, None);

    let missing_name = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                translations: Some(vec![BundleTranslationUpdateInput {
                    locale: "fr".to_owned(),
                    name: None,
                    description: Some(Some("French description".to_owned())),
                }]),
                ..Default::default()
            },
        )
        .await
        .expect_err("a new locale requires a name");
    assert!(matches!(missing_name, BundleError::InvalidInput(_)));
    let after_rejected_locale = service
        .get_bundle(tenant_id, created.id, None)
        .await
        .expect("read after rejection");
    assert!(
        after_rejected_locale
            .translations
            .iter()
            .all(|translation| translation.locale != "fr")
    );

    let retained = service
        .update_bundle(tenant_id, created.id, UpdateBundleInput::default())
        .await
        .expect("omitted owner and metadata retain their values");
    assert_eq!(retained.bundle_product_id, Some(owner_product_id));
    assert_eq!(retained.metadata, serde_json::json!({"source": "initial"}));

    let cleared = service
        .update_bundle(
            tenant_id,
            created.id,
            UpdateBundleInput {
                bundle_product_id: Some(None),
                metadata: Some(None),
                ..Default::default()
            },
        )
        .await
        .expect("explicit owner and metadata clears");
    assert_eq!(cleared.bundle_product_id, None);
    assert_eq!(cleared.metadata, serde_json::json!({}));
}

#[tokio::test]
async fn adds_and_removes_bundle_items() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();

    insert_test_product(&db, tenant_id, product_id).await;

    let bundle = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "kit-1".to_string(),
                bundle_type: Some("flexible".to_string()),
                status: Some("active".to_string()),
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .unwrap();

    // Add item
    let added_item = service
        .add_bundle_item(
            tenant_id,
            bundle.id,
            BundleItemInput {
                product_id,
                variant_id: None,
                quantity: 3,
                is_optional: Some(true),
                discount_rate: None,
                position: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(added_item.product_id, product_id);
    assert_eq!(added_item.quantity, 3);
    assert!(added_item.is_optional);

    // Verify bundle has item
    let fetched = service
        .get_bundle(tenant_id, bundle.id, None)
        .await
        .unwrap();
    assert_eq!(fetched.items.len(), 1);

    // Remove item
    service
        .remove_bundle_item(tenant_id, bundle.id, added_item.id)
        .await
        .unwrap();

    let fetched_empty = service
        .get_bundle(tenant_id, bundle.id, None)
        .await
        .unwrap();
    assert_eq!(fetched_empty.items.len(), 0);
}

#[tokio::test]
async fn distinguishes_product_owned_bundles_from_component_membership() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let owner_product = Uuid::new_v4();
    let component_product = Uuid::new_v4();

    insert_test_product(&db, tenant_id, owner_product).await;
    insert_test_product(&db, tenant_id, component_product).await;

    let owned_bundle = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: Some(owner_product),
                slug: "owner-bundle".to_string(),
                bundle_type: Some("fixed".to_string()),
                status: Some("active".to_string()),
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![BundleItemInput {
                    product_id: component_product,
                    variant_id: None,
                    quantity: 1,
                    is_optional: None,
                    discount_rate: None,
                    position: None,
                }],
            },
        )
        .await
        .unwrap();

    let owner_result = service
        .get_owned_bundle_for_product(tenant_id, owner_product, None)
        .await
        .unwrap()
        .expect("owner product should resolve its bundle");
    assert_eq!(owner_result.id, owned_bundle.id);

    assert!(
        service
            .get_owned_bundle_for_product(tenant_id, component_product, None)
            .await
            .unwrap()
            .is_none()
    );

    let owner_filtered_list = service
        .list_bundles(
            tenant_id,
            BundleFilter {
                search: None,
                status: None,
                bundle_type: None,
                owner_product_id: Some(owner_product),
            },
            1,
            10,
            None,
        )
        .await
        .unwrap();
    assert_eq!(owner_filtered_list.total, 1);
    assert_eq!(owner_filtered_list.items[0].id, owned_bundle.id);

    let duplicate_owner_error = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: Some(owner_product),
                slug: "duplicate-owner-bundle".to_string(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .expect_err("a Product may own only one bundle");
    assert!(matches!(
        duplicate_owner_error,
        BundleError::OwnerProductAlreadyHasBundle(product_id) if product_id == owner_product
    ));
}

#[tokio::test]
async fn rejects_variant_from_a_different_selected_component_product() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let variant_product_id = Uuid::new_v4();
    let selected_product_id = Uuid::new_v4();
    let variant_id = Uuid::new_v4();

    insert_test_product(&db, tenant_id, variant_product_id).await;
    insert_test_product(&db, tenant_id, selected_product_id).await;
    insert_test_variant(&db, tenant_id, variant_product_id, variant_id).await;

    let error = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "wrong-variant-product".to_string(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: None,
                translations: vec![],
                items: vec![BundleItemInput {
                    product_id: selected_product_id,
                    variant_id: Some(variant_id),
                    quantity: 1,
                    is_optional: None,
                    discount_rate: None,
                    position: None,
                }],
            },
        )
        .await
        .expect_err("a Variant cannot be selected for a different Product");

    assert!(matches!(
        error,
        BundleError::InvalidInput(message)
            if message == "Bundle item variant does not belong to the selected product"
    ));
}

#[tokio::test]
async fn rejects_invalid_bundle_values_before_writing() {
    let db = setup_test_db().await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    insert_test_product(&db, tenant_id, product_id).await;

    let invalid_discount = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "invalid-discount".to_string(),
                bundle_type: Some("unknown".to_string()),
                status: None,
                discount_type: Some("percentage".to_string()),
                discount_value: Some(Decimal::new(101, 0)),
                metadata: None,
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .expect_err("invalid bundle type must be rejected");
    assert!(matches!(invalid_discount, BundleError::InvalidInput(_)));

    let bundle = service
        .create_bundle(
            tenant_id,
            CreateBundleInput {
                bundle_product_id: None,
                slug: "valid-bundle".to_string(),
                bundle_type: None,
                status: None,
                discount_type: None,
                discount_value: None,
                metadata: Some(serde_json::json!({"source": "test"})),
                translations: vec![],
                items: vec![],
            },
        )
        .await
        .unwrap();

    let invalid_item = service
        .add_bundle_item(
            tenant_id,
            bundle.id,
            BundleItemInput {
                product_id,
                variant_id: None,
                quantity: 0,
                is_optional: None,
                discount_rate: None,
                position: None,
            },
        )
        .await
        .expect_err("zero quantity must be rejected");
    assert!(matches!(invalid_item, BundleError::InvalidInput(_)));
}

#[tokio::test]
async fn structural_proof_required_and_receipt_replays_without_product() {
    use rustok_product_bundles::services::BundleCommandContext;
    use rustok_product_ports::{
        ProductStructuralReference, ProductStructuralReferencePort, ProductVariantParentReference,
    };
    use sea_orm::{DatabaseTransaction, DbErr};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::Arc;

    struct MalformedVariant;
    #[async_trait::async_trait]
    impl ProductStructuralReferencePort for MalformedVariant {
        type Transaction = DatabaseTransaction;
        type StorageError = DbErr;
        async fn read_product_in_tx(
            &self,
            _: &DatabaseTransaction,
            tenant_id: Uuid,
            product_id: Uuid,
        ) -> Result<Option<ProductStructuralReference>, DbErr> {
            Ok(Some(ProductStructuralReference {
                tenant_id,
                product_id,
            }))
        }
        async fn read_variant_parent_in_tx(
            &self,
            _: &DatabaseTransaction,
            tenant_id: Uuid,
            _: Uuid,
        ) -> Result<Option<ProductVariantParentReference>, DbErr> {
            Ok(Some(ProductVariantParentReference {
                tenant_id,
                variant_id: Uuid::new_v4(),
                product_id: Uuid::new_v4(),
            }))
        }
        async fn lock_product_in_tx(
            &self,
            _: &DatabaseTransaction,
            _: Uuid,
            _: Uuid,
        ) -> Result<Option<ProductStructuralReference>, DbErr> {
            panic!("Bundle must not acquire a competing Product source lock")
        }
    }
    let db = setup_test_db().await;
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    let variant_id = Uuid::new_v4();
    insert_test_product(&db, tenant_id, product_id).await;
    insert_test_variant(&db, tenant_id, product_id, variant_id).await;
    let input = CreateBundleInput {
        bundle_product_id: None,
        slug: "structural-proof".into(),
        bundle_type: None,
        status: None,
        discount_type: None,
        discount_value: None,
        metadata: None,
        translations: vec![BundleTranslationInput {
            locale: "en".into(),
            name: "Proof".into(),
            description: None,
        }],
        items: vec![BundleItemInput {
            product_id,
            variant_id: Some(variant_id),
            quantity: 1,
            is_optional: Some(false),
            discount_rate: None,
            position: None,
        }],
    };
    let missing = BundleService::new(db.clone());
    assert!(matches!(
        missing.create_bundle(tenant_id, input.clone()).await,
        Err(BundleError::Database(_))
    ));
    let malformed = BundleService::new(db.clone())
        .with_product_reference_port(Some(Arc::new(MalformedVariant)));
    assert!(matches!(
        malformed.create_bundle(tenant_id, input.clone()).await,
        Err(BundleError::Database(_))
    ));
    assert!(matches!(
        missing
            .get_bundle_by_slug(tenant_id, "structural-proof", None)
            .await,
        Err(BundleError::SlugNotFound(_))
    ));
    let selected = BundleService::new(db).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let context = BundleCommandContext::new(tenant_id, None, "structural-proof-bundle");
    let created = selected
        .create_bundle_idempotent(context, input.clone())
        .await
        .unwrap();
    let replayed = missing
        .create_bundle_idempotent(context, input)
        .await
        .unwrap();
    assert_eq!(created.id, replayed.id);
    assert_eq!(created.items[0].variant_id, Some(variant_id));
}

#[tokio::test]
async fn selected_public_bundle_replay_does_not_revive_cascaded_items_or_owner() {
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_product_bundles_ports::{
        ProductBundlesReadPort as Read, ProductBundlesWritePort as Write,
    };
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::time::Duration;

    let db = setup_test_db().await;
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let component = Uuid::new_v4();
    let variant_parent = Uuid::new_v4();
    let variant = Uuid::new_v4();
    let survivor = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for id in [owner, component, variant_parent, survivor] {
        insert_test_product(&db, tenant, id).await;
    }
    insert_test_product(&db, other, foreign).await;
    insert_test_variant(&db, tenant, variant_parent, variant).await;
    let service = BundleService::new(db.clone()).with_product_reference_port(Some(
        rustok_product::in_process_product_structural_reference_port(),
    ));
    let ctx = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("bundle-test"),
            "en",
            "fk",
        )
        .with_deadline(Duration::from_secs(5))
    };
    let item = |product_id, variant_id| BundleItemInput {
        product_id,
        variant_id,
        quantity: 1,
        is_optional: None,
        discount_rate: None,
        position: None,
    };
    let input = |product, slug: &str, items| CreateBundleInput {
        bundle_product_id: Some(product),
        slug: slug.into(),
        bundle_type: None,
        status: None,
        discount_type: None,
        discount_value: None,
        metadata: None,
        translations: vec![],
        items,
    };
    let input_a = input(
        owner,
        "cascade-main",
        vec![
            item(component, None),
            item(variant_parent, Some(variant)),
            item(survivor, None),
        ],
    );
    let create_ctx = ctx(tenant).with_idempotency_key("bundle-create");
    assert!(
        Write::create_bundle(&service, ctx(tenant), input_a.clone())
            .await
            .is_err()
    );
    let a = Write::create_bundle(&service, create_ctx.clone(), input_a.clone())
        .await
        .unwrap();
    let b = Write::create_bundle(
        &service,
        ctx(other).with_idempotency_key("bundle-other"),
        input(foreign, "cascade-other", vec![]),
    )
    .await
    .unwrap();
    for (table, column, id) in [
        ("product_variants", "id", variant),
        ("products", "id", component),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!("DELETE FROM {table} WHERE {column} = ?1 AND tenant_id = ?2"),
            [id.into(), tenant.into()],
        ))
        .await
        .unwrap();
    }
    let current = Read::get_bundle(&service, ctx(tenant), a.id, None)
        .await
        .unwrap();
    assert_eq!(current.items.len(), 1);
    assert_eq!(current.items[0].product_id, survivor);
    assert_eq!(current.items[0].position, 2);
    let missing_product = BundleService::new(db.clone());
    let replay = Write::create_bundle(&missing_product, create_ctx.clone(), input_a.clone())
        .await
        .unwrap();
    assert_eq!(replay.items.len(), 3);
    assert_eq!(
        Read::get_bundle(&service, ctx(tenant), a.id, None)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "DELETE FROM products WHERE id = ?1 AND tenant_id = ?2",
        [owner.into(), tenant.into()],
    ))
    .await
    .unwrap();
    assert_eq!(
        Read::get_bundle(&service, ctx(tenant), a.id, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    assert_eq!(
        Write::create_bundle(&missing_product, create_ctx, input_a)
            .await
            .unwrap()
            .id,
        a.id
    );
    assert!(
        Read::get_owned_bundle_for_product(&service, ctx(tenant), owner, None)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        Read::get_bundle(&service, ctx(other), b.id, None)
            .await
            .unwrap()
            .id,
        b.id
    );
}
