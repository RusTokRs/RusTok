/// Verify that a category and every ancestor are active.
///
/// Structural topic commands and restore use the same category-tree lifecycle invariant:
/// a child of an archived ancestor is not an active placement target even when its own
/// lifecycle row is absent.
pub(super) async fn ensure_category_tree_target_is_active_in_tx(
    port: &dyn crate::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    let categories = super::category::CategoryService::load_categories_in_tx(txn, storage).await?;
    let category_ids = categories
        .iter()
        .map(|category| category.id)
        .collect::<Vec<_>>();
    let parent_by_id = load_category_parents_in_tx(port, txn, storage, &category_ids).await?;
    validate_parent_map(&parent_by_id)?;

    let lifecycle_rows = storage
        .rows::<forum_category_lifecycle::Entity>()
        .all(txn)
        .await?;
    let lifecycle_by_category = lifecycle_rows
        .into_iter()
        .map(|lifecycle| (lifecycle.category_id, lifecycle))
        .collect::<HashMap<_, _>>();

    if !parent_by_id.contains_key(&category_id) || lifecycle_by_category.contains_key(&category_id)
    {
        return Err(ForumError::Validation(
            "Forum content cannot be placed in an archived category".to_string(),
        ));
    }

    ensure_restore_ancestors_are_active(&parent_by_id, &lifecycle_by_category, category_id)
}

/// Verify that a deleted topic/reply can be restored into its category tree.
pub(super) async fn ensure_category_restore_target_is_active_in_tx(
    port: &dyn crate::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    ensure_category_tree_target_is_active_in_tx(port, txn, storage, category_id).await
}

async fn load_category_parents_in_tx(
    port: &dyn crate::ports::taxonomy::ForumTaxonomyPort,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, Option<Uuid>>> {
    let parents = port
        .load_category_parents(txn.into(), storage.for_adapter(), category_ids)
        .await?;
    crate::services::category_hierarchy::validate_category_parent_projection(
        category_ids,
        &parents,
    )?;
    Ok(parents)
}

fn collect_subtree_ids(
    parent_by_id: &HashMap<Uuid, Option<Uuid>>,
    root_id: Uuid,
) -> ForumResult<Vec<Uuid>> {
    let mut children_by_parent = HashMap::<Uuid, Vec<Uuid>>::new();
    for (category_id, parent_id) in parent_by_id {
        if let Some(parent_id) = parent_id {
            children_by_parent
                .entry(*parent_id)
                .or_default()
                .push(*category_id);
        }
    }
    for children in children_by_parent.values_mut() {
        children.sort();
    }

    let mut result = Vec::new();
    let mut stack = vec![root_id];
    let mut visited = HashSet::new();
    while let Some(category_id) = stack.pop() {
        if !visited.insert(category_id) {
            return Err(ForumError::Validation(
                "Forum category hierarchy cycle".to_string(),
            ));
        }
        result.push(category_id);
        if result.len() > MAX_FORUM_CATEGORY_TREE_NODES as usize {
            return Err(ForumError::Validation(format!(
                "Forum category subtree exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES} nodes"
            )));
        }
        if let Some(children) = children_by_parent.get(&category_id) {
            stack.extend(children.iter().rev().copied());
        }
    }
    Ok(result)
}

fn ensure_restore_ancestors_are_active(
    parent_by_id: &HashMap<Uuid, Option<Uuid>>,
    lifecycle_by_category: &HashMap<Uuid, forum_category_lifecycle::Model>,
    root_id: Uuid,
) -> ForumResult<()> {
    let mut parent_id = parent_by_id.get(&root_id).copied().flatten();
    while let Some(current_id) = parent_id {
        if !parent_by_id.contains_key(&current_id) {
            return Err(ForumError::Validation(format!(
                "Forum category tree references missing or foreign parent {current_id}"
            )));
        }
        if lifecycle_by_category.contains_key(&current_id) {
            return Err(ForumError::Validation(
                "Category subtree cannot be restored beneath an archived ancestor".to_string(),
            ));
        }
        parent_id = parent_by_id.get(&current_id).copied().flatten();
    }
    Ok(())
}

fn validate_parent_map(parent_by_id: &HashMap<Uuid, Option<Uuid>>) -> ForumResult<()> {
    for category_id in parent_by_id.keys().copied() {
        let mut current_id = category_id;
        let mut depth = 0usize;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(current_id) {
                return Err(ForumError::Validation(
                    "Forum category hierarchy cycle".to_string(),
                ));
            }
            let parent_id = parent_by_id.get(&current_id).ok_or_else(|| {
                ForumError::Validation(format!(
                    "Forum category tree references missing category {current_id}"
                ))
            })?;
            let Some(parent_id) = *parent_id else {
                break;
            };
            if !parent_by_id.contains_key(&parent_id) {
                return Err(ForumError::Validation(format!(
                    "Forum category tree references missing or foreign parent {parent_id}"
                )));
            }
            depth += 1;
            if depth > MAX_FORUM_CATEGORY_TREE_DEPTH {
                return Err(ForumError::Validation(format!(
                    "Forum category tree exceeds the maximum depth of {MAX_FORUM_CATEGORY_TREE_DEPTH}"
                )));
            }
            current_id = parent_id;
        }
    }
    Ok(())
}

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use sea_orm::{ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter};
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;

use crate::dto::{
    CategorySubtreeLifecycleResponse, MAX_FORUM_CATEGORY_TREE_DEPTH, MAX_FORUM_CATEGORY_TREE_NODES,
};
use crate::entities::forum_category_lifecycle;
use crate::error::{ForumError, ForumResult};
use crate::services::rbac::enforce_scope;

/// Transactional category lifecycle owner with inherited projection invalidation.
pub(super) struct CategoryLifecycleProjectionOwnerService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    db: DatabaseConnection,
    port: std::sync::Arc<dyn crate::ports::taxonomy::ForumTaxonomyPort>,
}

impl CategoryLifecycleProjectionOwnerService {
    pub(super) fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            db,
            port: std::sync::Arc::new(crate::ports::taxonomy::NoopForumTaxonomyPort),
        }
    }

    pub(super) fn with_event_bus(
        mut self,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub(super) fn with_port(
        mut self,
        port: std::sync::Arc<dyn crate::ports::taxonomy::ForumTaxonomyPort>,
    ) -> Self {
        self.port = port;
        self
    }

    pub(super) async fn archive_subtree(
        &self,
        storage: StorageScope,
        root_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        self.set_subtree_archived(storage, root_id, security, true, Action::Manage)
            .await
    }

    pub(super) async fn archive_subtree_for_delete(
        &self,
        storage: StorageScope,
        root_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        self.set_subtree_archived(storage, root_id, security, true, Action::Delete)
            .await
    }

    pub(super) async fn restore_subtree(
        &self,
        storage: StorageScope,
        root_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        self.set_subtree_archived(storage, root_id, security, false, Action::Manage)
            .await
    }

    async fn set_subtree_archived(
        &self,
        storage: StorageScope,
        root_id: Uuid,
        security: SecurityContext,
        archived: bool,
        required_action: Action,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        enforce_scope(&security, Resource::ForumCategories, required_action)?;
        let txn = begin_storage_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        self.port
            .lock_category_hierarchy_writer_in_tx(&txn, storage.for_adapter())
            .await?;

        let categories =
            super::category::CategoryService::load_categories_in_tx(&txn, storage).await?;
        if !categories.iter().any(|category| category.id == root_id) {
            return Err(ForumError::CategoryNotFound(root_id));
        }

        let category_ids = categories.iter().map(|c| c.id).collect::<Vec<_>>();
        let parent_by_id =
            load_category_parents_in_tx(&*self.port, &txn, storage, &category_ids).await?;
        validate_parent_map(&parent_by_id)?;

        let lifecycle_rows = storage
            .rows::<forum_category_lifecycle::Entity>()
            .all(&txn)
            .await?;
        let lifecycle_by_category = lifecycle_rows
            .into_iter()
            .map(|lifecycle| (lifecycle.category_id, lifecycle))
            .collect::<HashMap<_, _>>();

        let affected_category_ids = collect_subtree_ids(&parent_by_id, root_id)?;
        if !archived {
            ensure_restore_ancestors_are_active(&parent_by_id, &lifecycle_by_category, root_id)?;
        }

        let now = Utc::now();
        let changed_category_ids = affected_category_ids
            .iter()
            .copied()
            .filter(|id| lifecycle_by_category.contains_key(id) != archived)
            .collect::<Vec<_>>();
        // Database triggers require children to be archived before their parents.
        if archived {
            for &category_id in changed_category_ids.iter().rev() {
                storage
                    .insert_on::<forum_category_lifecycle::Entity>(
                        &txn,
                        [forum_category_lifecycle::Model {
                            category_id,
                            archived_at: now.into(),
                            updated_at: now.into(),
                        }],
                    )
                    .await?;
            }
        } else {
            for &category_id in &changed_category_ids {
                let deleted = forum_category_lifecycle::Entity::delete_many()
                    .filter(storage.predicate::<forum_category_lifecycle::Entity>())
                    .filter(forum_category_lifecycle::Column::CategoryId.eq(category_id))
                    .exec(&txn)
                    .await?;
                if deleted.rows_affected != 1 {
                    return Err(ForumError::Validation(format!(
                        "Forum category {category_id} archive marker changed during restore"
                    )));
                }
            }
        }

        if !changed_category_ids.is_empty() {
            super::projection_invalidation::publish_forum_projection_scope_on_postgres_in_tx(
                self.event_bus.as_ref(),
                &txn,
                storage,
                security.user_id,
            )
            .await?;
        }
        txn.commit().await?;

        let archived_at = if archived {
            lifecycle_by_category
                .get(&root_id)
                .map(|lifecycle| lifecycle.archived_at.to_rfc3339())
                .or_else(|| Some(now.to_rfc3339()))
        } else {
            None
        };

        Ok(CategorySubtreeLifecycleResponse {
            root_id,
            archived,
            archived_at,
            affected_count: affected_category_ids.len() as u32,
            changed_count: changed_category_ids.len() as u32,
            affected_category_ids,
            changed_category_ids,
        })
    }
}
