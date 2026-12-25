use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_taxonomy::{
    CreateTaxonomyTermInput, SetTaxonomyCategoryPlacementInput, TaxonomyError, TaxonomyModule,
    TaxonomyScopeType, TaxonomyService, TaxonomyTermKind,
};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TaxonomyService) {
    let db = setup_test_db().await;
    let manager = SchemaManager::new(&db);
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("taxonomy migration should apply");
    }
    let service = TaxonomyService::new(db.clone());
    (db, service)
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

use rustok_taxonomy::ModuleTermCreateInput;
use sea_orm::TransactionTrait;

async fn create_term(
    service: &TaxonomyService,
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    scope_type: TaxonomyScopeType,
    scope_value: Option<&str>,
    name: &str,
) -> Uuid {
    if scope_type == TaxonomyScopeType::Module {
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
                scope_value.expect("module scope value required"),
                ModuleTermCreateInput {
                    locale: "en".to_string(),
                    name: name.to_string(),
                    slug: None,
                    canonical_key: Some(format!(
                        "{}-{}",
                        name.to_ascii_lowercase(),
                        Uuid::new_v4()
                    )),
                },
            )
            .await
            .expect("module term should be created");
        txn.commit().await.expect("transaction should commit");
        term_id
    } else {
        service
            .create_term(
                tenant_id,
                admin(),
                CreateTaxonomyTermInput {
                    kind,
                    scope_type,
                    scope_value: scope_value.map(str::to_owned),
                    locale: "en".to_string(),
                    name: name.to_string(),
                    slug: None,
                    canonical_key: Some(format!(
                        "{}-{}",
                        name.to_ascii_lowercase(),
                        Uuid::new_v4()
                    )),
                    description: None,
                    aliases: Vec::new(),
                },
            )
            .await
            .expect("term should be created")
    }
}

#[tokio::test]
async fn category_kind_uses_existing_term_and_route_contract() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Engineering",
    )
    .await;

    let term = service
        .get_term(tenant_id, admin(), category_id, "en", None)
        .await
        .expect("category should load through generic Taxonomy read");
    assert_eq!(term.kind, TaxonomyTermKind::Category);
    assert_eq!(term.name, "Engineering");
    assert_eq!(term.effective_locale, "en");

    let placement = service
        .get_category_placement(tenant_id, admin(), category_id)
        .await
        .expect("new category should have an effective root placement");
    assert_eq!(placement.term_id, category_id);
    assert_eq!(placement.parent_id, None);
    assert_eq!(placement.position, 0);
}

#[tokio::test]
async fn category_placement_accepts_same_scope_and_rejects_cycle() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let root = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Root",
    )
    .await;
    let child = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Child",
    )
    .await;

    let placement = service
        .set_category_placement(
            tenant_id,
            admin(),
            child,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(root),
                position: 7,
            },
        )
        .await
        .expect("same-scope parent should be accepted");
    assert_eq!(placement.parent_id, Some(root));
    assert_eq!(placement.position, 7);

    let err = service
        .set_category_placement(
            tenant_id,
            admin(),
            root,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(child),
                position: 0,
            },
        )
        .await
        .expect_err("moving a root under its descendant must fail");
    assert!(err.to_string().contains("cycle"));
}

#[tokio::test]
async fn category_placement_rejects_cross_scope_parent_and_non_category_child() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let global = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Global",
    )
    .await;
    let module = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Module,
        Some("forum"),
        "Forum",
    )
    .await;

    let err = service
        .set_category_placement(
            tenant_id,
            admin(),
            global,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(module),
                position: 0,
            },
        )
        .await
        .expect_err("cross-scope hierarchy must fail");
    assert!(err.to_string().contains("same Taxonomy scope"));

    let tag = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Tag,
        TaxonomyScopeType::Global,
        None,
        "Tag",
    )
    .await;
    let err = service
        .set_category_placement(
            tenant_id,
            admin(),
            tag,
            SetTaxonomyCategoryPlacementInput {
                parent_id: None,
                position: 0,
            },
        )
        .await
        .expect_err("Tag must not enter Category hierarchy");
    assert!(matches!(err, TaxonomyError::Validation(_)));
}

#[tokio::test]
async fn generic_placement_cannot_move_module_owned_categories() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let parent = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Module,
        Some("product"),
        "Product parent",
    )
    .await;
    let child = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Module,
        Some("product"),
        "Product child",
    )
    .await;

    for parent_id in [Some(parent), None] {
        let error = service
            .set_category_placement(
                tenant_id,
                admin(),
                child,
                SetTaxonomyCategoryPlacementInput {
                    parent_id,
                    position: 7,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, TaxonomyError::Forbidden(_)));
    }
    let placement = service
        .get_category_placement(tenant_id, admin(), child)
        .await
        .unwrap();
    assert_eq!(placement.parent_id, None);
    assert_eq!(placement.position, 0);
}

#[tokio::test]
async fn generic_category_delete_cannot_bypass_module_owner_cleanup() {
    struct UnexpectedCleanup;
    #[async_trait::async_trait]
    impl
        rustok_taxonomy::TaxonomyCategoryDeleteCleanupPort<
            sea_orm::DatabaseTransaction,
            rustok_taxonomy::TaxonomyError,
        > for UnexpectedCleanup
    {
        async fn cleanup_in_tx(
            &self,
            _txn: &sea_orm::DatabaseTransaction,
            _tenant_id: Uuid,
            _category_id: Uuid,
        ) -> Result<(), TaxonomyError> {
            panic!("module category must be refused before generic cleanup");
        }
    }

    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Module,
        Some("product"),
        "Product category",
    )
    .await;
    let error = service
        .delete_category_with_cleanup(tenant_id, category, admin(), &UnexpectedCleanup)
        .await
        .unwrap_err();
    assert!(matches!(error, TaxonomyError::Forbidden(_)));
    assert!(
        service
            .get_term(tenant_id, admin(), category, "en", None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn transactional_module_leaf_delete_rejects_stale_revision_before_cleanup() {
    struct UnexpectedCleanup;
    #[async_trait::async_trait]
    impl
        rustok_taxonomy::TaxonomyCategoryDeleteCleanupPort<
            sea_orm::DatabaseTransaction,
            rustok_taxonomy::TaxonomyError,
        > for UnexpectedCleanup
    {
        async fn cleanup_in_tx(
            &self,
            _txn: &sea_orm::DatabaseTransaction,
            _tenant_id: Uuid,
            _category_id: Uuid,
        ) -> Result<(), TaxonomyError> {
            panic!("stale revision must be refused before cleanup");
        }
    }
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Module,
        Some("product"),
        "Delete target",
    )
    .await;
    let txn = db.begin().await.unwrap();
    let revision = rustok_taxonomy::lock_category_owner_revision_in_tx(&txn, tenant_id, category)
        .await
        .unwrap()
        .revision;
    let error = rustok_taxonomy::delete_module_leaf_category_in_tx(
        &txn,
        tenant_id,
        category,
        "product",
        revision + 1,
        &UnexpectedCleanup,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, TaxonomyError::Conflict(_)));
    txn.rollback().await.unwrap();
    assert!(
        service
            .get_term(tenant_id, admin(), category, "en", None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn category_placement_rejects_parent_from_another_tenant() {
    let (_db, service) = setup().await;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let child = create_term(
        &service,
        tenant_a,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Tenant A",
    )
    .await;
    let foreign_parent = create_term(
        &service,
        tenant_b,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Tenant B",
    )
    .await;

    let err = service
        .set_category_placement(
            tenant_a,
            admin(),
            child,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(foreign_parent),
                position: 0,
            },
        )
        .await
        .expect_err("cross-tenant parent must fail closed");
    assert!(matches!(err, TaxonomyError::TermNotFound(id) if id == foreign_parent));
}

#[tokio::test]
async fn sqlite_storage_guard_rejects_tag_rows_and_cycle_through_implicit_root() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let root = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Storage Root",
    )
    .await;
    let child = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        TaxonomyScopeType::Global,
        None,
        "Storage Child",
    )
    .await;
    service
        .set_category_placement(
            tenant_id,
            admin(),
            child,
            SetTaxonomyCategoryPlacementInput {
                parent_id: Some(root),
                position: 0,
            },
        )
        .await
        .expect("child placement should be valid");

    let tag = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Tag,
        TaxonomyScopeType::Global,
        None,
        "Storage Tag",
    )
    .await;
    let err = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO taxonomy_category_hierarchy (tenant_id, term_id, parent_term_id, position) VALUES (?, ?, NULL, ?)",
            vec![tenant_id.into(), tag.into(), 0.into()],
        ))
        .await
        .expect_err("storage must reject a Tag hierarchy row even without the service");
    assert!(err.to_string().contains("not a Category"));

    let err = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO taxonomy_category_hierarchy (tenant_id, term_id, parent_term_id, position) VALUES (?, ?, ?, ?)",
            vec![tenant_id.into(), root.into(), child.into(), 0.into()],
        ))
        .await
        .expect_err("storage must reject a cycle when the root had no placement row");
    assert!(err.to_string().contains("cycle"));
}
