use crate::ports::taxonomy::{ForumTaxonomyConnection, ForumTaxonomyPort, NoopForumTaxonomyPort};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::instrument;

use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Alias, Expr, OnConflict, Query},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{
    Action, Resource, StorageScope,
    bound_table::{PARTITION, begin_storage_write},
};
use rustok_core::SecurityContext;

use crate::dto::{MAX_FORUM_CATEGORY_TREE_DEPTH, MAX_FORUM_CATEGORY_TREE_NODES};
use crate::entities::{forum_category, forum_category_policy};
use crate::error::{ForumError, ForumResult};
use crate::services::projection_invalidation::publish_forum_projection_scope_on_postgres_in_tx;
use crate::services::rbac::enforce_scope;
use crate::visibility::ForumCategoryVisibility;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryVisibilityPolicy {
    pub category_id: Uuid,
    pub configured_visibility: Option<ForumCategoryVisibility>,
    pub effective_visibility: ForumCategoryVisibility,
    pub effective_from_category_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumCategoryVisibilityPolicyInput {
    pub visibility: ForumCategoryVisibility,
}

/// Forum-owned category visibility policy.
///
/// The root default is public. A nullable row override may only narrow a category
/// and its descendants to authenticated users. Clearing a local override is
/// allowed only when the effective parent remains public, so a child can never
/// broaden an authenticated ancestor.
pub struct ForumCategoryVisibilityPolicyService {
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
    db: DatabaseConnection,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
}

impl ForumCategoryVisibilityPolicyService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            event_bus: None,
            db,
            taxonomy_port: Arc::new(NoopForumTaxonomyPort),
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    pub async fn get(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumCategoryVisibilityPolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        CategoryVisibilitySnapshot::load_with_port(
            self.taxonomy_port.as_ref(),
            &self.db,
            (&self.db).into(),
            storage,
        )
        .await?
        .policy(category_id)
    }

    #[instrument(skip_all)]
    pub async fn set(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        input: SetForumCategoryVisibilityPolicyInput,
    ) -> ForumResult<ForumCategoryVisibilityPolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;

        let txn = begin_storage_write(&self.db).await?;
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let snapshot = CategoryVisibilitySnapshot::load_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
        )
        .await?;
        let current = snapshot.policy(category_id)?;

        let requested_override = match input.visibility {
            ForumCategoryVisibility::Authenticated => Some(ForumCategoryVisibility::Authenticated),
            ForumCategoryVisibility::Public => {
                if snapshot.parent_effective(category_id)?.effective_visibility
                    == ForumCategoryVisibility::Authenticated
                {
                    return Err(ForumError::Validation(
                        "Forum category visibility cannot broaden an authenticated ancestor"
                            .to_string(),
                    ));
                }
                None
            }
        };

        // Compare local, not effective, visibility: an explicit child
        // restriction must survive a later change to its ancestor.
        if current.configured_visibility == requested_override {
            txn.commit().await?;
            return Ok(current);
        }

        let mut query = Query::insert();
        query
            .into_table(forum_category_policy::Entity)
            .columns(
                [
                    PARTITION,
                    "category_id",
                    "allows_topics",
                    "visibility_override",
                    "updated_at",
                ]
                .map(Alias::new),
            )
            .values([
                Expr::val(storage.for_adapter()),
                Expr::val(category_id),
                Expr::val(true),
                Expr::val(requested_override.map(ForumCategoryVisibility::as_str)),
                Expr::val(Utc::now().fixed_offset()),
            ])
            .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?
            .on_conflict(
                OnConflict::column(forum_category_policy::Column::CategoryId)
                    .update_columns([
                        forum_category_policy::Column::VisibilityOverride,
                        forum_category_policy::Column::UpdatedAt,
                    ])
                    .action_and_where(storage.predicate::<forum_category_policy::Entity>())
                    .to_owned(),
            );
        if txn.execute(&query).await?.rows_affected() != 1 {
            return Err(ForumError::CategoryNotFound(category_id));
        }

        let result = CategoryVisibilitySnapshot::load_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
        )
        .await?
        .policy(category_id)?;
        publish_forum_projection_scope_on_postgres_in_tx(
            self.event_bus.as_ref(),
            &txn,
            storage,
            security.user_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }

    pub(crate) async fn hidden_category_ids_for_viewer(
        &self,
        storage: StorageScope,
        is_authenticated: bool,
    ) -> ForumResult<Vec<Uuid>> {
        if is_authenticated {
            return Ok(Vec::new());
        }

        let snapshot = CategoryVisibilitySnapshot::load_with_port(
            self.taxonomy_port.as_ref(),
            &self.db,
            (&self.db).into(),
            storage,
        )
        .await?;
        let mut hidden = Vec::new();
        for category_id in snapshot.parents.keys().copied() {
            if snapshot.resolve(category_id)?.effective_visibility
                == ForumCategoryVisibility::Authenticated
            {
                hidden.push(category_id);
            }
        }
        hidden.sort_unstable();
        Ok(hidden)
    }

    /// Resolves one exact category without exposing whether a denied target exists.
    pub(crate) async fn is_category_visible_to_viewer(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        is_authenticated: bool,
    ) -> ForumResult<bool> {
        if is_authenticated {
            return Ok(storage
                .rows::<forum_category::Entity>()
                .filter(forum_category::Column::Id.eq(category_id))
                .one(&self.db)
                .await?
                .is_some());
        }

        let snapshot = CategoryVisibilitySnapshot::load_with_port(
            self.taxonomy_port.as_ref(),
            &self.db,
            (&self.db).into(),
            storage,
        )
        .await?;
        match snapshot.resolve(category_id) {
            Ok(resolved) => Ok(resolved.effective_visibility == ForumCategoryVisibility::Public),
            Err(ForumError::CategoryNotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Transaction-compatible base floor for provider-aware topic audience checks.
pub(crate) async fn is_category_public_to_anonymous_with_port<C: ConnectionTrait>(
    port: &dyn ForumTaxonomyPort,
    db: &C,
    taxonomy_connection: ForumTaxonomyConnection<'_>,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<bool> {
    let snapshot =
        CategoryVisibilitySnapshot::load_with_port(port, db, taxonomy_connection, storage).await?;
    match snapshot.resolve(category_id) {
        Ok(resolved) => Ok(resolved.effective_visibility == ForumCategoryVisibility::Public),
        Err(ForumError::CategoryNotFound(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

struct CategoryVisibilitySnapshot {
    parents: HashMap<Uuid, Option<Uuid>>,
    overrides: HashMap<Uuid, ForumCategoryVisibility>,
}

impl CategoryVisibilitySnapshot {
    async fn load_with_port<C>(
        port: &dyn crate::ports::taxonomy::ForumTaxonomyPort,
        db: &C,
        taxonomy_connection: ForumTaxonomyConnection<'_>,
        storage: StorageScope,
    ) -> ForumResult<Self>
    where
        C: ConnectionTrait,
    {
        let categories = storage
            .rows::<forum_category::Entity>()
            .order_by_asc(forum_category::Column::Id)
            .limit(MAX_FORUM_CATEGORY_TREE_NODES + 1)
            .all(db)
            .await?;
        if categories.len() > MAX_FORUM_CATEGORY_TREE_NODES as usize {
            return Err(ForumError::Validation(format!(
                "Forum category visibility tree exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES} nodes"
            )));
        }

        let category_ids = categories.iter().map(|c| c.id).collect::<Vec<_>>();
        let parents = port
            .load_category_parents(taxonomy_connection, storage.for_adapter(), &category_ids)
            .await?;
        crate::services::category_hierarchy::validate_category_parent_projection(
            &category_ids,
            &parents,
        )?;
        let mut overrides = HashMap::new();
        for policy in storage
            .rows::<forum_category_policy::Entity>()
            .all(db)
            .await?
        {
            if let Some(visibility) = policy.visibility_override {
                if visibility != ForumCategoryVisibility::Authenticated {
                    return Err(ForumError::Validation(
                        "Forum category visibility storage contains a broadening override"
                            .to_string(),
                    ));
                }
                overrides.insert(policy.category_id, visibility);
            }
        }

        let snapshot = Self { parents, overrides };
        for category_id in snapshot.parents.keys().copied().collect::<Vec<_>>() {
            snapshot.resolve(category_id)?;
        }
        Ok(snapshot)
    }

    fn policy(&self, category_id: Uuid) -> ForumResult<ForumCategoryVisibilityPolicy> {
        let resolved = self.resolve(category_id)?;
        Ok(ForumCategoryVisibilityPolicy {
            category_id,
            configured_visibility: self.overrides.get(&category_id).copied(),
            effective_visibility: resolved.effective_visibility,
            effective_from_category_id: resolved.effective_from_category_id,
        })
    }

    fn parent_effective(&self, category_id: Uuid) -> ForumResult<ResolvedVisibility> {
        let parent_id = self
            .parents
            .get(&category_id)
            .copied()
            .ok_or(ForumError::CategoryNotFound(category_id))?;
        match parent_id {
            Some(parent_id) => self.resolve(parent_id),
            None => Ok(ResolvedVisibility {
                effective_visibility: ForumCategoryVisibility::Public,
                effective_from_category_id: None,
            }),
        }
    }

    fn resolve(&self, category_id: Uuid) -> ForumResult<ResolvedVisibility> {
        if !self.parents.contains_key(&category_id) {
            return Err(ForumError::CategoryNotFound(category_id));
        }

        let mut current = Some(category_id);
        let mut visited = HashSet::new();
        let mut depth = 0usize;
        while let Some(current_id) = current {
            if depth > MAX_FORUM_CATEGORY_TREE_DEPTH {
                return Err(ForumError::Validation(format!(
                    "Forum category visibility tree exceeds the maximum depth of {MAX_FORUM_CATEGORY_TREE_DEPTH}"
                )));
            }
            if !visited.insert(current_id) {
                return Err(ForumError::Validation(
                    "Forum category visibility tree contains a hierarchy cycle".to_string(),
                ));
            }
            if let Some(visibility) = self.overrides.get(&current_id).copied() {
                return Ok(ResolvedVisibility {
                    effective_visibility: visibility,
                    effective_from_category_id: Some(current_id),
                });
            }
            current = self.parents.get(&current_id).copied().ok_or_else(|| {
                ForumError::Validation(format!(
                    "Forum category visibility tree references missing category {current_id}"
                ))
            })?;
            depth += 1;
        }

        Ok(ResolvedVisibility {
            effective_visibility: ForumCategoryVisibility::Public,
            effective_from_category_id: None,
        })
    }
}

#[derive(Clone, Copy)]
struct ResolvedVisibility {
    effective_visibility: ForumCategoryVisibility,
    effective_from_category_id: Option<Uuid>,
}
