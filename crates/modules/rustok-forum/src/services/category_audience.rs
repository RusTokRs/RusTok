use std::collections::{HashMap, HashSet};

use chrono::Utc;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Statement,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::begin_storage_write};
use rustok_core::SecurityContext;
use tracing::instrument;

use crate::audience::ForumAudienceConstraints;
use crate::dto::{MAX_FORUM_CATEGORY_TREE_DEPTH, MAX_FORUM_CATEGORY_TREE_NODES};
use crate::entities::{forum_category, forum_category_audience_policy};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{ForumTaxonomyConnection, ForumTaxonomyPort, NoopForumTaxonomyPort};
use crate::services::audience_policy::{
    AudienceLayer, AudiencePolicy, AudienceScope, CategoryScope,
};
use crate::services::rbac::enforce_scope;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryAudiencePolicyLayer {
    pub category_id: Uuid,
    pub constraints: ForumAudienceConstraints,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ForumCategoryAudiencePolicy {
    pub category_id: Uuid,
    pub configured_constraints: Option<ForumAudienceConstraints>,
    /// Root-to-target non-empty layers. Every layer must allow the viewer.
    pub effective_layers: Vec<ForumCategoryAudiencePolicyLayer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetForumCategoryAudiencePolicyInput {
    /// An empty constraint set clears the local layer and restores inheritance.
    pub constraints: ForumAudienceConstraints,
}

/// Forum-owned persistence for richer category audience layers.
///
/// Each category contributes at most one normalized local layer. Layers inherit
/// root-to-leaf as a conjunction, so a child layer can narrow but never broaden
/// an ancestor. Managed reads and replacement share the selected hierarchy and storage binding.
pub struct ForumCategoryAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn ForumTaxonomyPort>,
    event_bus: Option<rustok_core::events::TransactionalEventBus>,
}

impl ForumCategoryAudiencePolicyService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            taxonomy_port: std::sync::Arc::new(NoopForumTaxonomyPort),
            event_bus: None,
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    pub fn with_taxonomy_port(
        mut self,
        port: std::sync::Arc<dyn crate::ForumTaxonomyPort>,
    ) -> Self {
        self.taxonomy_port = port;
        self
    }

    /// Policy details may contain explicit user and group identifiers and are
    /// therefore restricted to category managers rather than public readers.
    pub async fn get(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumCategoryAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        let result = load_category_audience_policy_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            category_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip_all)]
    pub async fn set(
        &self,
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        input: SetForumCategoryAudiencePolicyInput,
    ) -> ForumResult<ForumCategoryAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let constraints = input.constraints.normalize()?;

        let txn = begin_storage_write(&self.db).await?;
        lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
        load_category_ancestor_ids_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            category_id,
        )
        .await?;

        forum_category_audience_policy::Entity::delete_many()
            .filter(storage.predicate::<forum_category_audience_policy::Entity>())
            .filter(forum_category_audience_policy::Column::CategoryId.eq(category_id))
            .exec(&txn)
            .await?;

        if !constraints_are_empty(&constraints) {
            storage
                .insert_legacy_on::<forum_category_audience_policy::Entity>(
                    &txn,
                    forum_category_audience_policy::ActiveModel {
                        category_id: Set(category_id),
                        minimum_trust_level: Set(constraints.minimum_trust_level.map(i16::from)),
                        updated_at: Set(Utc::now().into()),
                        ..Default::default()
                    },
                )
                .await?;
            super::audience_storage::insert_audience_selectors_in_tx::<CategoryScope>(
                &txn,
                storage,
                category_id,
                "category_id",
                &constraints,
            )
            .await?;
        }

        let result = load_category_audience_policy_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            storage,
            category_id,
        )
        .await?;
        crate::services::projection_invalidation::publish_forum_projection_scope_on_postgres_in_tx(
            self.event_bus.as_ref(),
            &txn,
            storage,
            security.user_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}

pub(crate) async fn load_category_audience_policy_with_port<C: ConnectionTrait>(
    port: &dyn ForumTaxonomyPort,
    db: &C,
    taxonomy_connection: ForumTaxonomyConnection<'_>,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<ForumCategoryAudiencePolicy> {
    let ancestor_ids =
        load_category_ancestor_ids_with_port(port, db, taxonomy_connection, storage, category_id)
            .await?;
    let generic = category_audience_policy_from_ancestors::<C, CategoryScope>(
        db,
        storage,
        category_id,
        ancestor_ids,
    )
    .await?;
    Ok(ForumCategoryAudiencePolicy {
        category_id: generic.subject_id,
        configured_constraints: generic.configured_constraints,
        effective_layers: generic
            .effective_layers
            .into_iter()
            .map(|l| ForumCategoryAudiencePolicyLayer {
                category_id: l.subject_id,
                constraints: l.constraints,
            })
            .collect(),
    })
}

pub(super) async fn category_audience_policy_from_ancestors<
    C: ConnectionTrait,
    S: AudienceScope,
>(
    db: &C,
    storage: StorageScope,
    category_id: Uuid,
    ancestor_ids: Vec<Uuid>,
) -> ForumResult<AudiencePolicy<S>> {
    let layers = load_local_layers::<C, S>(db, storage, &ancestor_ids).await?;
    let configured_constraints = layers.get(&category_id).cloned();
    let effective_layers = ancestor_ids
        .into_iter()
        .filter_map(|ancestor_id| {
            layers
                .get(&ancestor_id)
                .cloned()
                .map(|constraints| AudienceLayer::new(ancestor_id, constraints))
        })
        .collect();
    Ok(AudiencePolicy::new(
        category_id,
        configured_constraints,
        effective_layers,
    ))
}

pub(crate) async fn load_category_ancestor_ids_with_port<C>(
    port: &dyn crate::ports::taxonomy::ForumTaxonomyPort,
    db: &C,
    taxonomy_connection: ForumTaxonomyConnection<'_>,
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<Vec<Uuid>>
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
            "Forum category audience tree exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES} nodes"
        )));
    }

    let category_ids = categories.iter().map(|c| c.id).collect::<Vec<_>>();
    // Refuse an absent/foreign Forum category before invoking owner hierarchy.
    if !category_ids.contains(&category_id) {
        return Err(ForumError::CategoryNotFound(category_id));
    }
    let parents = port
        .load_category_parents(taxonomy_connection, storage.for_adapter(), &category_ids)
        .await?;
    crate::services::category_hierarchy::validate_category_parent_projection(
        &category_ids,
        &parents,
    )?;
    if !parents.contains_key(&category_id) {
        return Err(ForumError::CategoryNotFound(category_id));
    }

    let mut current = Some(category_id);
    let mut ancestors = Vec::new();
    let mut visited = HashSet::new();
    let mut depth = 0usize;
    while let Some(current_id) = current {
        if depth > MAX_FORUM_CATEGORY_TREE_DEPTH {
            return Err(ForumError::Validation(format!(
                "Forum category audience tree exceeds the maximum depth of {MAX_FORUM_CATEGORY_TREE_DEPTH}"
            )));
        }
        if !visited.insert(current_id) {
            return Err(ForumError::Validation(
                "Forum category audience tree contains a hierarchy cycle".to_string(),
            ));
        }
        ancestors.push(current_id);
        current = parents.get(&current_id).copied().ok_or_else(|| {
            ForumError::Validation(format!(
                "Forum category audience tree references missing or foreign category {current_id}"
            ))
        })?;
        depth += 1;
    }
    ancestors.reverse();
    Ok(ancestors)
}

async fn load_local_layers<C, S: AudienceScope>(
    db: &C,
    storage: StorageScope,
    category_ids: &[Uuid],
) -> ForumResult<HashMap<Uuid, ForumAudienceConstraints>>
where
    C: ConnectionTrait,
{
    crate::services::audience_storage::load_audience_layers_raw(
        db,
        storage,
        category_ids,
        S::TABLE_PREFIX,
        "category_id",
    )
    .await
}

pub(super) fn constraints_are_empty(constraints: &ForumAudienceConstraints) -> bool {
    constraints.roles_any.is_empty()
        && constraints.minimum_trust_level.is_none()
        && constraints.channel_members_any.is_empty()
        && constraints.group_members_any.is_empty()
        && constraints.allow_user_ids.is_empty()
        && constraints.deny_user_ids.is_empty()
}

pub(crate) async fn lock_category_tree_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> ForumResult<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                [tenant_id.to_string().into()],
            ))
            .await?;
            Ok(())
        }
        DatabaseBackend::Sqlite => Ok(()),
        backend => Err(ForumError::Validation(format!(
            "Forum category audience policy does not support {backend:?}"
        ))),
    }
}
