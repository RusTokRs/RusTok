use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_taxonomy::{
    ModuleTermCreateInput, ModuleTermUpdateInput, SetTaxonomyCategoryPlacementInput,
    SetTaxonomyCategoryPresentationInput, TaxonomyModule, TaxonomyOwnerCategoryReader,
    TaxonomyScopeType, TaxonomyService, TaxonomyTermKind, entities::taxonomy_term_translation,
    update_module_term_in_tx,
};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

async fn setup() -> (sea_orm::DatabaseConnection, TaxonomyService) {
    setup_on(setup_test_db().await).await
}

async fn setup_on(
    db: sea_orm::DatabaseConnection,
) -> (sea_orm::DatabaseConnection, TaxonomyService) {
    let schema_manager = SchemaManager::new(&db);
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("failed to run taxonomy migration");
    }
    let service = TaxonomyService::new(db.clone());
    (db, service)
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

async fn create_term(
    service: &TaxonomyService,
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    scope_value: &str,
    name: &str,
    slug: &str,
    description: Option<&str>,
) -> Uuid {
    let txn = service
        .database()
        .begin()
        .await
        .expect("transaction should start");
    let term_id = service
        .create_module_term_in_tx(
            &txn,
            tenant_id,
            kind,
            scope_value,
            ModuleTermCreateInput {
                locale: "en".to_owned(),
                name: name.to_owned(),
                slug: Some(slug.to_owned()),
                canonical_key: Some(slug.to_owned()),
            },
        )
        .await
        .expect("taxonomy term should be created");

    if let Some(desc) = description {
        taxonomy_term_translation::Entity::update_many()
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .filter(taxonomy_term_translation::Column::Locale.eq("en"))
            .col_expr(
                taxonomy_term_translation::Column::Description,
                sea_orm::sea_query::Expr::value(Some(desc.to_string())),
            )
            .exec(&txn)
            .await
            .expect("description should be written");
    }
    txn.commit().await.expect("transaction should commit");
    term_id
}

#[tokio::test]
async fn category_owner_reader_batches_canonical_copy_hierarchy_and_presentation() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let foreign_tenant_id = Uuid::new_v4();

    let parent_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "forum",
        "General",
        "general",
        Some("General discussion"),
    )
    .await;
    let child_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "forum",
        "Support",
        "support",
        Some("Support in English"),
    )
    .await;
    let tag_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Tag,
        "forum",
        "Noise",
        "noise",
        None,
    )
    .await;
    let foreign_category_id = create_term(
        &service,
        foreign_tenant_id,
        TaxonomyTermKind::Category,
        "forum",
        "Foreign",
        "foreign",
        None,
    )
    .await;

    let txn = service
        .database()
        .begin()
        .await
        .expect("transaction should start");
    update_module_term_in_tx(
        &txn,
        tenant_id,
        child_id,
        &admin(),
        TaxonomyTermKind::Category,
        "forum",
        ModuleTermUpdateInput {
            locale: "ar".to_owned(),
            name: Some("الدعم".to_owned()),
            slug: Some("support-ar".to_owned()),
        },
    )
    .await
    .expect("Arabic category copy should be added");

    taxonomy_term_translation::Entity::update_many()
        .filter(taxonomy_term_translation::Column::TermId.eq(child_id))
        .filter(taxonomy_term_translation::Column::Locale.eq("ar"))
        .col_expr(
            taxonomy_term_translation::Column::Description,
            sea_orm::sea_query::Expr::value(Some("الدعم بالعربية".to_string())),
        )
        .exec(&txn)
        .await
        .expect("Arabic category description should be written");
    txn.commit().await.expect("transaction should commit");
    service
        .set_category_placement(
            tenant_id,
            admin(),
            child_id,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(parent_id),
                position: 4,
            },
        )
        .await
        .expect("Category placement should be written");
    service
        .set_category_presentation(
            tenant_id,
            admin(),
            child_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("support-badge".to_owned()),
                color: Some("#F0A".to_owned()),
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(0),
            },
            None,
        )
        .await
        .expect("Category presentation should be written");

    let reader = TaxonomyOwnerCategoryReader::new(db);
    let categories = reader
        .load_scoped_categories(
            tenant_id,
            TaxonomyScopeType::Module,
            Some(" Forum! "),
            Some(&[child_id, parent_id, tag_id, foreign_category_id]),
            "ar",
            Some("en"),
        )
        .await
        .expect("Category owner projection should succeed");

    assert_eq!(categories.len(), 2);
    let child = categories
        .iter()
        .find(|category| category.id == child_id)
        .expect("child Category should be projected");
    assert_eq!(child.scope_value.as_deref(), Some("forum"));
    assert_eq!(child.requested_locale, "ar");
    assert_eq!(child.effective_locale, "ar");
    assert_eq!(child.available_locales, vec!["ar", "en"]);
    assert_eq!(child.name, "الدعم");
    assert_eq!(child.slug, "support-ar");
    assert_eq!(child.description.as_deref(), Some("الدعم بالعربية"));
    assert_eq!(child.parent_id, Some(parent_id));
    assert_eq!(child.position, 4);
    assert_eq!(child.icon_key.as_deref(), Some("support-badge"));
    assert_eq!(child.color.as_deref(), Some("#ff00aa"));
    assert_eq!(child.image_media_id, None);
    assert_eq!(child.cover_media_id, None);
    assert_eq!(child.presentation_revision, 1);

    let parent = categories
        .iter()
        .find(|category| category.id == parent_id)
        .expect("parent Category should be projected");
    assert_eq!(parent.requested_locale, "ar");
    assert_eq!(parent.effective_locale, "en");
    assert_eq!(parent.available_locales, vec!["en"]);
    assert_eq!(parent.name, "General");
    assert_eq!(parent.description.as_deref(), Some("General discussion"));
    assert_eq!(parent.parent_id, None);
    assert_eq!(parent.position, 0);
    assert_eq!(parent.icon_key, None);
    assert_eq!(parent.color, None);
    assert_eq!(parent.presentation_revision, 0);

    assert!(!categories.iter().any(|category| category.id == tag_id));
    assert!(
        !categories
            .iter()
            .any(|category| category.id == foreign_category_id)
    );
}

#[tokio::test]
async fn category_owner_reader_keeps_empty_identity_page_empty() {
    let (db, _service) = setup().await;
    let reader = TaxonomyOwnerCategoryReader::new(db);

    let categories = reader
        .load_scoped_categories(
            Uuid::new_v4(),
            TaxonomyScopeType::Module,
            Some("forum"),
            Some(&[]),
            "en",
            None,
        )
        .await
        .expect("empty Category identity page should be accepted");

    assert!(categories.is_empty());
}

#[tokio::test]
async fn strict_module_parent_projection_never_fills_missing_placements_as_roots() {
    use rustok_taxonomy::entities::taxonomy_category_hierarchy;
    let (db, service) = setup().await;
    let tenant = Uuid::new_v4();
    let id = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "forum",
        "Help",
        "help",
        None,
    )
    .await;
    // Generic term creation may not have materialized a placement yet. The
    // strict consumer API must fail, not invent a public root for damaged data.
    taxonomy_category_hierarchy::Entity::delete_many()
        .filter(taxonomy_category_hierarchy::Column::TenantId.eq(tenant))
        .filter(taxonomy_category_hierarchy::Column::TermId.eq(id))
        .exec(&db)
        .await
        .unwrap();
    let error = TaxonomyOwnerCategoryReader::load_module_category_parents_in_strict(
        &db,
        tenant,
        "forum",
        &[id],
    )
    .await
    .unwrap_err();
    assert!(matches!(error, rustok_taxonomy::TaxonomyError::Conflict(_)));
}

#[cfg(feature = "service")]
#[tokio::test]
async fn product_hierarchy_grpc_reads_only_exact_tenant_and_product_membership() {
    use std::{sync::Arc, time::Duration};

    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
    use rustok_taxonomy_ports::{
        ProductCategoryParentsReadPort, TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM,
        grpc::{GrpcProductCategoryParentsProvider, ProductCategoryParentsGrpcService},
    };
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::Server;

    use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, Statement};

    // This optional URL must identify a fresh disposable database: the test runs actual
    // migrations and does not silently reuse the platform or another test's database.
    let (db, owner) = match std::env::var("RUSTOK_TAXONOMY_PRODUCT_HIERARCHY_TEST_DATABASE_URL") {
        Ok(url) => {
            assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
            let db = Database::connect(ConnectOptions::new(url).max_connections(2).to_owned())
                .await
                .unwrap();
            setup_on(db).await
        }
        Err(std::env::VarError::NotPresent) => setup().await,
        Err(error) => panic!("invalid Taxonomy hierarchy test configuration: {error}"),
    };
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let parent = Uuid::new_v4();
    let child = Uuid::new_v4();
    let wrong_module = Uuid::new_v4();
    let write = |category_id, parent_id, scope: &str| SyncModuleCategoryInput {
        category_id,
        parent_id,
        module_scope: scope.into(),
        canonical_key: format!("product-category-{category_id}"),
        locale: "en".into(),
        name: "Category".into(),
        slug: format!("category-{category_id}"),
        aliases: vec![],
        description: None,
        position: 0,
        icon_key: None,
        color: None,
    };
    let tx = db.begin().await.unwrap();
    for row in [
        write(parent, None, "product"),
        write(child, Some(parent), "product"),
        write(wrong_module, None, "forum"),
    ] {
        sync_module_category_in_tx(&tx, tenant, row).await.unwrap();
    }
    tx.commit().await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}", listener.local_addr().unwrap());
    let token = "product-hierarchy-fixture";
    let service = ProductCategoryParentsGrpcService::new(Arc::new(owner), token, [tenant])
        .unwrap()
        .into_server();
    let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        Server::builder()
            .add_service(service)
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                let _ = shutdown.await;
            })
            .await
    });
    let remote = GrpcProductCategoryParentsProvider::new(&uri, token, true, None).unwrap();
    let denied =
        GrpcProductCategoryParentsProvider::new(&uri, "term-names-only", true, None).unwrap();
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("product.catalog"),
            "en",
            "hierarchy-fixture",
        )
        .with_claim(TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM)
        .with_deadline(Duration::from_secs(3))
    };

    let initial = remote
        .read_product_category_parents(context(tenant), vec![child, parent])
        .await
        .unwrap();
    assert_eq!(
        initial,
        [(parent, None), (child, Some(parent))]
            .into_iter()
            .collect()
    );
    // The parent outside the request still stays a proven parent, never a fabricated root.
    let subset = remote
        .read_product_category_parents(context(tenant), vec![child])
        .await
        .unwrap();
    assert_eq!(subset[&child], Some(parent));
    let err = remote
        .read_product_category_parents(context(tenant), vec![child, wrong_module])
        .await
        .unwrap_err();
    assert_eq!(err.kind, PortErrorKind::Conflict);
    let err = remote
        .read_product_category_parents(context(tenant), vec![Uuid::new_v4()])
        .await
        .unwrap_err();
    assert_eq!(err.kind, PortErrorKind::Conflict);
    let err = remote
        .read_product_category_parents(context(foreign), vec![child])
        .await
        .unwrap_err();
    assert_eq!(err.kind, PortErrorKind::Forbidden);
    let err = denied
        .read_product_category_parents(context(tenant), vec![child])
        .await
        .unwrap_err();
    assert_eq!(err.kind, PortErrorKind::Forbidden);
    let err = remote
        .read_product_category_parents(context(tenant), vec![child, child])
        .await
        .unwrap_err();
    assert_eq!(err.kind, PortErrorKind::Validation);

    let tx = db.begin().await.unwrap();
    sync_module_category_in_tx(&tx, tenant, write(child, None, "product"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let moved = remote
        .read_product_category_parents(context(tenant), vec![child])
        .await
        .unwrap();
    assert_eq!(moved[&child], None);
    if db.get_database_backend() == DbBackend::Postgres {
        let blocker = db.begin().await.unwrap();
        blocker
            .execute_unprepared("LOCK TABLE taxonomy_category_hierarchy IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();
        // Keep the lock held across the entire client budget so a server-side backend
        // still waiting after the reply can be detected through pg_locks.
        let observer = match std::env::var("RUSTOK_TAXONOMY_PRODUCT_HIERARCHY_TEST_DATABASE_URL") {
            Ok(url) => Database::connect(url).await.unwrap(),
            Err(_) => unreachable!("PostgreSQL is selected explicitly"),
        };
        let waiting = || async {
            observer.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE relation = 'taxonomy_category_hierarchy'::regclass AND NOT granted) AS waiting",
            )).await.unwrap().unwrap().try_get::<bool>("", "waiting").unwrap()
        };
        let (failed, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                remote.read_product_category_parents(
                    context(tenant).with_deadline(Duration::from_secs(1)),
                    vec![child]
                ),
                async {
                    while !waiting().await {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                },
            )
        })
        .await
        .expect("Taxonomy SQL lock was not observed within the test budget");
        assert_eq!(failed.unwrap_err().kind, PortErrorKind::Timeout);
        assert!(
            !waiting().await,
            "Taxonomy SQL was still waiting after the request deadline"
        );
        blocker.rollback().await.unwrap();
        assert_eq!(
            remote
                .read_product_category_parents(context(tenant), vec![child])
                .await
                .unwrap()[&child],
            None
        );
    }
    let _ = stop.send(());
    task.await.unwrap().unwrap();
}
