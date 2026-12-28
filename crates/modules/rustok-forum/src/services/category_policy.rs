use std::collections::HashMap;
use tracing::instrument;

use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, TransactionTrait,
    sea_query::{Alias, OnConflict, Query},
};
use uuid::Uuid;

use rustok_api::{Action, Resource, StorageScope, bound_table::PARTITION};
use rustok_core::SecurityContext;

use crate::dto::{CategoryTopicPolicyResponse, UpdateCategoryTopicPolicyInput};
use crate::entities::{forum_category, forum_category_policy};
use crate::error::{ForumError, ForumResult};
use crate::services::rbac::enforce_scope;

pub(super) struct CategoryTopicPolicyService {
    db: DatabaseConnection,
}

impl CategoryTopicPolicyService {
    pub(super) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(super) async fn get(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        ensure_category_exists(&self.db, tenant_id, category_id).await?;
        let policy = forum_category_policy::Entity::find_by_id(category_id)
            .filter(forum_category_policy::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?;
        Ok(CategoryTopicPolicyResponse {
            category_id,
            allows_topics: policy.map(|policy| policy.allows_topics).unwrap_or(true),
        })
    }

    #[instrument(skip_all)]
    pub(super) async fn set(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryTopicPolicyInput,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = self.db.begin().await?;
        // Match composite updates: take the tree scope before the parent row
        // and the database policy guard's advisory lock.
        super::category_audience::lock_category_tree_in_tx(&txn, tenant_id).await?;
        let storage = super::storage_scope(tenant_id)?;
        super::category::CategoryService::find_category_for_update_in_tx(
            &txn,
            storage,
            category_id,
        )
        .await?;
        upsert_category_topic_policy_in_tx(&txn, storage, category_id, input.allows_topics).await?;
        txn.commit().await?;

        Ok(CategoryTopicPolicyResponse {
            category_id,
            allows_topics: input.allows_topics,
        })
    }

    pub(crate) async fn flags_for_categories(
        &self,
        tenant_id: Uuid,
        category_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, bool>> {
        if category_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let policies = forum_category_policy::Entity::find()
            .filter(forum_category_policy::Column::TenantId.eq(tenant_id))
            .filter(forum_category_policy::Column::CategoryId.is_in(category_ids.to_vec()))
            .all(&self.db)
            .await?;
        Ok(policies
            .into_iter()
            .map(|policy| (policy.category_id, policy.allows_topics))
            .collect())
    }
}

/// Shared write for standalone and composite category commands. The caller
/// must hold the category writer scope and have admitted the tenant-local row
/// (or inserted it in this transaction). Never overwrite visibility here.
pub(super) async fn upsert_category_topic_policy_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    category_id: Uuid,
    allows_topics: bool,
) -> ForumResult<()> {
    let mut query = Query::insert();
    query
        .into_table(forum_category_policy::Entity)
        .columns([PARTITION, "category_id", "allows_topics", "updated_at"].map(Alias::new))
        .values([
            storage.for_adapter().into(),
            category_id.into(),
            allows_topics.into(),
            Utc::now().fixed_offset().into(),
        ])
        .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?
        .on_conflict(
            OnConflict::column(forum_category_policy::Column::CategoryId)
                .update_columns([
                    forum_category_policy::Column::AllowsTopics,
                    forum_category_policy::Column::UpdatedAt,
                ])
                .action_and_where(storage.predicate::<forum_category_policy::Entity>())
                .to_owned(),
        );
    if txn.execute(&query).await?.rows_affected() != 1 {
        return Err(ForumError::CategoryNotFound(category_id));
    }
    Ok(())
}

async fn ensure_category_exists(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> ForumResult<()> {
    let exists = forum_category::Entity::find_by_id(category_id)
        .filter(forum_category::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?;
    if exists.is_none() {
        return Err(ForumError::CategoryNotFound(category_id));
    }
    Ok(())
}
