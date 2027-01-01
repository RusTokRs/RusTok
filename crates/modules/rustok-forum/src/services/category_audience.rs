use std::collections::{HashMap, HashSet};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope};
use rustok_core::SecurityContext;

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
/// an ancestor. Evaluation and owner-read composition remain separate slices.
pub struct ForumCategoryAudiencePolicyService {
    db: DatabaseConnection,
    taxonomy_port: std::sync::Arc<dyn ForumTaxonomyPort>,
}

impl ForumCategoryAudiencePolicyService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            taxonomy_port: std::sync::Arc::new(NoopForumTaxonomyPort),
        }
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
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<ForumCategoryAudiencePolicy> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = self.db.begin().await?;
        lock_category_tree_in_tx(&txn, tenant_id).await?;
        let result = load_category_audience_policy_with_port(
            self.taxonomy_port.as_ref(),
            &txn,
            (&txn).into(),
            super::storage_scope(tenant_id)?,
            category_id,
        )
        .await?;
        txn.commit().await?;
        Ok(result)
    }
}

pub(super) async fn insert_roles(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    // Ideal: single generic helper replaces 4× copy-paste across
    // category/topic audience services (P2#2). String conversion matches
    // `UserRole::Display` ("admin", "customer", etc.) as stored in
    // `forum_category_audience_roles.role`.
    crate::services::audience_storage::insert_roles_raw(
        txn,
        "forum_category_audience_roles",
        tenant_id,
        category_id,
        "category_id",
        &constraints
            .roles_any
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>(),
    )
    .await
}

pub(super) async fn insert_channels(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_channels_raw(
        txn,
        "forum_category_audience_channels",
        tenant_id,
        category_id,
        "category_id",
        &constraints.channel_members_any,
    )
    .await
}

pub(super) async fn insert_groups(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_groups_raw(
        txn,
        "forum_category_audience_groups",
        tenant_id,
        category_id,
        "category_id",
        &constraints.group_members_any,
    )
    .await
}

pub(super) async fn insert_users(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    constraints: &ForumAudienceConstraints,
) -> ForumResult<()> {
    crate::services::audience_storage::insert_users_raw(
        txn,
        "forum_category_audience_users",
        tenant_id,
        category_id,
        "category_id",
        &constraints.allow_user_ids,
        "allow",
    )
    .await?;
    crate::services::audience_storage::insert_users_raw(
        txn,
        "forum_category_audience_users",
        tenant_id,
        category_id,
        "category_id",
        &constraints.deny_user_ids,
        "deny",
    )
    .await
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

#[path = "category_audience_owner.rs"]
pub mod owner;
pub use owner::ForumCategoryAudiencePolicyOwnerService;
