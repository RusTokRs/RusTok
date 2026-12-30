use std::collections::HashSet;
use std::sync::Arc;

use sea_orm::{ColumnTrait, DatabaseConnection, QueryFilter};
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use crate::dto::{
    CategoryPlacementResponse, MAX_FORUM_CATEGORY_TREE_NODES, MoveCategoryInput,
    MoveCategoryResponse, ReorderCategorySiblingsInput, ReorderCategorySiblingsResponse,
};
use crate::entities::forum_category_lifecycle;
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{ForumTaxonomyPort, NoopForumTaxonomyPort};
use crate::services::rbac::enforce_scope;

pub(super) struct CategoryCommandProjectionOwnerService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    db: DatabaseConnection,
    port: Arc<dyn ForumTaxonomyPort>,
}

impl CategoryCommandProjectionOwnerService {
    pub(super) fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            db,
            port: Arc::new(NoopForumTaxonomyPort),
        }
    }

    pub(super) fn with_event_bus(
        mut self,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub(super) fn with_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.port = port;
        self
    }

    pub(super) async fn move_category(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        input: MoveCategoryInput,
    ) -> ForumResult<MoveCategoryResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = begin_storage_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        self.port
            .lock_category_hierarchy_writer_in_tx(&txn, storage.for_adapter())
            .await?;

        let categories =
            super::category::CategoryService::load_categories_in_tx(&txn, storage).await?;
        let category_ids = categories
            .into_iter()
            .map(|category| category.id)
            .collect::<HashSet<_>>();
        if !category_ids.contains(&category_id) {
            return Err(ForumError::CategoryNotFound(category_id));
        }
        if let Some(parent_id) = input.parent_id
            && !category_ids.contains(&parent_id)
        {
            return Err(ForumError::Validation(format!(
                "Category parent {parent_id} does not exist in the tenant"
            )));
        }
        if let Some(parent_id) = input.parent_id {
            let category_archived = storage
                .rows::<forum_category_lifecycle::Entity>()
                .filter(forum_category_lifecycle::Column::CategoryId.eq(category_id))
                .one(&txn)
                .await?
                .is_some();
            if !category_archived {
                super::category_lifecycle::ensure_category_tree_target_is_active_in_tx(
                    self.port.as_ref(),
                    &txn,
                    storage,
                    parent_id,
                )
                .await
                .map_err(|error| match error {
                    ForumError::Validation(_) => ForumError::Validation(
                        "active forum category cannot have archived parent".to_string(),
                    ),
                    error => error,
                })?;
            }
        }
        let position = i32::try_from(input.position).map_err(|_| {
            ForumError::Validation("Category sibling position exceeds i32 range".to_string())
        })?;
        let updated = super::category::taxonomy_sync::move_category_in_tx(
            &*self.port,
            &txn,
            storage,
            category_id,
            input.parent_id,
            position,
        )
        .await?;
        let moved = updated
            .iter()
            .find(|p| p.id == category_id)
            .cloned()
            .ok_or_else(|| {
                ForumError::Validation(
                    "Moved category was not persisted in sibling order".to_string(),
                )
            })?;
        super::projection_invalidation::publish_forum_projection_scope_on_postgres_in_tx(
            self.event_bus.as_ref(),
            &txn,
            storage,
            security.user_id,
        )
        .await?;
        txn.commit().await?;
        Ok(MoveCategoryResponse { moved, updated })
    }

    pub(super) async fn reorder_siblings(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        input: ReorderCategorySiblingsInput,
    ) -> ForumResult<ReorderCategorySiblingsResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        if input.ordered_category_ids.len() > MAX_FORUM_CATEGORY_TREE_NODES as usize {
            return Err(ForumError::Validation(format!(
                "Category sibling order exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES}"
            )));
        }
        let txn = begin_storage_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        self.port
            .lock_category_hierarchy_writer_in_tx(&txn, storage.for_adapter())
            .await?;
        let categories =
            super::category::CategoryService::load_categories_in_tx(&txn, storage).await?;
        let category_ids = categories
            .into_iter()
            .map(|category| category.id)
            .collect::<HashSet<_>>();
        if let Some(parent_id) = input.parent_id
            && !category_ids.contains(&parent_id)
        {
            return Err(ForumError::Validation(format!(
                "Category parent {parent_id} does not exist in the tenant"
            )));
        }
        for id in &input.ordered_category_ids {
            if !category_ids.contains(id) {
                return Err(ForumError::CategoryNotFound(*id));
            }
        }
        let current = super::category::taxonomy_sync::load_category_siblings_in_tx(
            &*self.port,
            &txn,
            storage,
            input.parent_id,
        )
        .await?;
        let current_set = current.iter().copied().collect::<HashSet<_>>();
        let requested = input.ordered_category_ids;
        let requested_set = requested.iter().copied().collect::<HashSet<_>>();
        if requested_set.len() != requested.len() {
            return Err(ForumError::Validation(
                "Category sibling order contains duplicate category ids".to_string(),
            ));
        }
        if requested_set != current_set || requested.len() != current.len() {
            return Err(ForumError::Validation(
                "Category sibling order must contain every direct child exactly once".to_string(),
            ));
        }
        super::category::taxonomy_sync::reorder_category_siblings_in_tx(
            &*self.port,
            &txn,
            storage,
            input.parent_id,
            &requested,
        )
        .await?;
        let siblings = requested
            .iter()
            .copied()
            .enumerate()
            .map(|(position, id)| {
                Ok::<_, ForumError>(CategoryPlacementResponse {
                    id,
                    parent_id: input.parent_id,
                    position: i32::try_from(position).map_err(|_| {
                        ForumError::Validation(
                            "Category sibling position exceeds i32 range".to_string(),
                        )
                    })?,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        super::projection_invalidation::publish_forum_projection_scope_on_postgres_in_tx(
            self.event_bus.as_ref(),
            &txn,
            storage,
            security.user_id,
        )
        .await?;
        txn.commit().await?;
        Ok(ReorderCategorySiblingsResponse {
            parent_id: input.parent_id,
            siblings,
        })
    }
}
