use std::sync::Arc;

use rustok_blog::dto::{
    CategoryPlacementResponse, CreateCategoryInput, MoveCategoryInput, UpdateCategoryInput,
};
use rustok_blog::services::{CategoryCommandService, CategoryService};
use rustok_blog::{BlogError, BlogModule};
use rustok_comments::CommentsModule;
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use rustok_taxonomy::entities::taxonomy_category_hierarchy;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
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
    for migration in CommentsModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("comments migration should apply");
    }
    db
}

struct NoopCategoryDeleteCleanup;

#[async_trait::async_trait]
impl rustok_blog::BlogCategoryDeleteCleanupPort for NoopCategoryDeleteCleanup {
    async fn cleanup_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _tenant_id: rustok_api::StorageScope,
        _category_id: Uuid,
    ) -> Result<(), rustok_blog::BlogError> {
        Ok(())
    }
}

fn services(db: &DatabaseConnection) -> (CategoryService, CategoryCommandService) {
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let port = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    (
        CategoryService::new(db.clone(), event_bus.clone())
            .with_taxonomy_port(port.clone())
            .with_category_delete_cleanup(Arc::new(NoopCategoryDeleteCleanup)),
        CategoryCommandService::new(db.clone(), event_bus).with_taxonomy_port(port),
    )
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

fn category_input(name: &str, parent_id: Option<Uuid>, position: i32) -> CreateCategoryInput {
    CreateCategoryInput {
        locale: "en".to_string(),
        name: name.to_string(),
        slug: Some(name.to_ascii_lowercase().replace(' ', "-")),
        description: None,
        parent_id,
        position: Some(position),
        settings: serde_json::json!({}),
    }
}

async fn create_category(
    service: &CategoryService,
    tenant_id: Uuid,
    name: &str,
    parent_id: Option<Uuid>,
    position: i32,
) -> Uuid {
    service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            category_input(name, parent_id, position),
        )
        .await
        .expect("category should be created")
}

async fn load_category(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CategoryPlacementResponse {
    let rows = taxonomy_category_hierarchy::Entity::find()
        .filter(taxonomy_category_hierarchy::Column::TenantId.eq(tenant_id))
        .all(db)
        .await
        .expect("hierarchy load should succeed");

    let map: std::collections::HashMap<Uuid, (Option<Uuid>, i32)> = rows
        .into_iter()
        .map(|r| (r.term_id, (r.parent_term_id, r.position)))
        .collect();

    let &(parent_id, position) = map
        .get(&category_id)
        .expect("category must exist in taxonomy hierarchy");

    let mut depth = 0;
    let mut curr = parent_id;
    while let Some(p) = curr {
        depth += 1;
        curr = map.get(&p).and_then(|&(next_p, _)| next_p);
    }

    CategoryPlacementResponse {
        id: category_id,
        parent_id,
        position,
        depth,
    }
}

#[tokio::test]
async fn create_inserts_at_dense_sibling_index_and_rejects_out_of_range_position() {
    let db = setup().await;
    let (category_service, _) = services(&db);
    let tenant_id = Uuid::new_v4();

    let first = create_category(&category_service, tenant_id, "First", None, 0).await;
    let last = create_category(&category_service, tenant_id, "Last", None, 1).await;
    let middle = create_category(&category_service, tenant_id, "Middle", None, 1).await;

    assert_eq!(load_category(&db, tenant_id, first).await.position, 0);
    assert_eq!(load_category(&db, tenant_id, middle).await.position, 1);
    assert_eq!(load_category(&db, tenant_id, last).await.position, 2);

    let invalid = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            category_input("Out of range", None, 4),
        )
        .await
        .expect_err("create position must be an insertion index inside the sibling list");
    assert!(matches!(invalid, BlogError::Validation(_)));
    assert_eq!(load_category(&db, tenant_id, first).await.position, 0);
    assert_eq!(load_category(&db, tenant_id, middle).await.position, 1);
    assert_eq!(load_category(&db, tenant_id, last).await.position, 2);
}

#[tokio::test]
async fn move_reorders_siblings_without_changing_their_parent() {
    let db = setup().await;
    let (category_service, command_service) = services(&db);
    let tenant_id = Uuid::new_v4();

    let first = create_category(&category_service, tenant_id, "First", None, 0).await;
    let second = create_category(&category_service, tenant_id, "Second", None, 1).await;
    let third = create_category(&category_service, tenant_id, "Third", None, 2).await;

    let reordered = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            third,
            admin(),
            MoveCategoryInput {
                parent_id: None,
                position: 0,
            },
        )
        .await
        .expect("same-parent sibling reordering must succeed");

    assert_eq!(reordered.moved.id, third);
    assert_eq!(reordered.moved.parent_id, None);
    assert_eq!(reordered.moved.position, 0);
    for (id, expected_position) in [(third, 0), (first, 1), (second, 2)] {
        let category = load_category(&db, tenant_id, id).await;
        assert_eq!(category.parent_id, None);
        assert_eq!(category.position, expected_position);
    }
}

#[tokio::test]
async fn move_reparents_subtree_and_failed_moves_leave_tree_unchanged() {
    let db = setup().await;
    let (category_service, command_service) = services(&db);
    let tenant_id = Uuid::new_v4();

    let root_a = create_category(&category_service, tenant_id, "Root A", None, 0).await;
    let root_b = create_category(&category_service, tenant_id, "Root B", None, 1).await;
    let child = create_category(&category_service, tenant_id, "Child", Some(root_a), 0).await;
    let grandchild =
        create_category(&category_service, tenant_id, "Grandchild", Some(child), 0).await;
    let destination_sibling =
        create_category(&category_service, tenant_id, "Destination", Some(root_b), 0).await;

    assert_eq!(load_category(&db, tenant_id, child).await.depth, 1);
    assert_eq!(load_category(&db, tenant_id, grandchild).await.depth, 2);

    category_service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            UpdateCategoryInput {
                locale: "en".to_string(),
                name: Some("Child Renamed".to_string()),
                slug: Some("child-renamed".to_string()),
                description: rustok_api::Patch::Keep,
                settings: None,
            },
        )
        .await
        .expect("localized update should not be a hierarchy placement write path");
    let unchanged = load_category(&db, tenant_id, child).await;
    assert_eq!(unchanged.position, 0);
    assert_eq!(unchanged.parent_id, Some(root_a));

    let moved = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            MoveCategoryInput {
                parent_id: Some(root_b),
                position: 0,
            },
        )
        .await
        .expect("child should move under the second root");
    assert_eq!(moved.moved.parent_id, Some(root_b));
    assert_eq!(moved.moved.depth, 1);
    assert_eq!(moved.moved.position, 0);
    let displaced = load_category(&db, tenant_id, destination_sibling).await;
    assert_eq!(displaced.parent_id, Some(root_b));
    assert_eq!(
        displaced.position, 1,
        "existing destination siblings must shift"
    );

    let child_after_reparent = load_category(&db, tenant_id, child).await;
    let grandchild_after_reparent = load_category(&db, tenant_id, grandchild).await;
    assert_eq!(child_after_reparent.parent_id, Some(root_b));
    assert_eq!(child_after_reparent.depth, 1);
    assert_eq!(grandchild_after_reparent.parent_id, Some(child));
    assert_eq!(grandchild_after_reparent.depth, 2);

    let moved_to_root = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            MoveCategoryInput {
                parent_id: None,
                position: 2,
            },
        )
        .await
        .expect("child should move to the root level");
    assert_eq!(moved_to_root.moved.parent_id, None);
    assert_eq!(moved_to_root.moved.depth, 0);
    assert!(
        moved_to_root
            .updated
            .iter()
            .any(|placement| placement.id == grandchild && placement.depth == 1)
    );
    assert_eq!(load_category(&db, tenant_id, grandchild).await.depth, 1);

    let self_parent = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            MoveCategoryInput {
                parent_id: Some(child),
                position: 0,
            },
        )
        .await
        .expect_err("a category cannot become its own parent");
    assert!(matches!(self_parent, BlogError::Validation(_)));

    let descendant_parent = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            MoveCategoryInput {
                parent_id: Some(grandchild),
                position: 0,
            },
        )
        .await
        .expect_err("a category cannot move beneath its own descendant");
    assert!(matches!(descendant_parent, BlogError::Validation(_)));

    let other_tenant = Uuid::new_v4();
    let foreign_parent =
        create_category(&category_service, other_tenant, "Foreign Root", None, 0).await;
    let foreign_parent_error = command_service
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child,
            admin(),
            MoveCategoryInput {
                parent_id: Some(foreign_parent),
                position: 0,
            },
        )
        .await
        .expect_err("cross-tenant parent must be rejected");
    assert!(matches!(foreign_parent_error, BlogError::Validation(_)));

    let unchanged_child = load_category(&db, tenant_id, child).await;
    let unchanged_grandchild = load_category(&db, tenant_id, grandchild).await;
    assert_eq!(unchanged_child.parent_id, None);
    assert_eq!(unchanged_child.depth, 0);
    assert_eq!(unchanged_grandchild.parent_id, Some(child));
    assert_eq!(unchanged_grandchild.depth, 1);
}

#[tokio::test]
async fn delete_rejects_non_leaf_and_compacts_remaining_siblings() {
    let db = setup().await;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let category_service = CategoryService::new(db.clone(), event_bus)
        .with_taxonomy_port(rustok_content_orchestration::in_process_blog_taxonomy_port(
            db.clone(),
        ))
        .with_category_delete_cleanup(Arc::new(NoopCategoryDeleteCleanup));
    let tenant_id = Uuid::new_v4();

    let parent = create_category(&category_service, tenant_id, "Parent", None, 0).await;
    let child_a = create_category(&category_service, tenant_id, "Child A", Some(parent), 0).await;
    let child_b = create_category(&category_service, tenant_id, "Child B", Some(parent), 1).await;
    let child_c = create_category(&category_service, tenant_id, "Child C", Some(parent), 2).await;

    let non_leaf_delete = category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            parent,
            admin(),
        )
        .await
        .expect_err("a category with children must not be deleted");
    assert!(matches!(non_leaf_delete, BlogError::Validation(_)));
    assert_eq!(load_category(&db, tenant_id, parent).await.depth, 0);
    assert_eq!(load_category(&db, tenant_id, child_a).await.position, 0);
    assert_eq!(load_category(&db, tenant_id, child_b).await.position, 1);
    assert_eq!(load_category(&db, tenant_id, child_c).await.position, 2);

    category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child_b,
            admin(),
        )
        .await
        .expect("leaf deletion should succeed");
    assert!(matches!(
        category_service
            .get(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                admin(),
                child_b,
                "en"
            )
            .await
            .expect_err("deleted category must disappear from the owner API"),
        BlogError::CategoryNotFound(_)
    ));
    assert_eq!(load_category(&db, tenant_id, child_a).await.position, 0);
    assert_eq!(load_category(&db, tenant_id, child_c).await.position, 1);

    category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child_c,
            admin(),
        )
        .await
        .expect("second leaf deletion should succeed");
    category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            child_a,
            admin(),
        )
        .await
        .expect("last child deletion should succeed");
    category_service
        .delete(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            parent,
            admin(),
        )
        .await
        .expect("parent should become deletable after all children are removed");
}
