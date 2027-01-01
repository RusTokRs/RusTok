use std::collections::HashMap;
use tracing::instrument;

use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryFilter,
    sea_query::{Alias, OnConflict, Query},
};
use uuid::Uuid;

use rustok_api::{
    Action, Resource, StorageScope,
    bound_table::{PARTITION, begin_storage_write},
};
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
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        ensure_category_exists(&self.db, storage, category_id).await?;
        let policy = storage
            .rows::<forum_category_policy::Entity>()
            .filter(forum_category_policy::Column::CategoryId.eq(category_id))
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
        storage: StorageScope,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryTopicPolicyInput,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        let txn = begin_storage_write(&self.db).await?;
        // Match composite updates: take the tree scope before the parent row
        // and the database policy guard's advisory lock.
        super::category_audience::lock_category_tree_in_tx(&txn, storage.for_adapter()).await?;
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
        storage: StorageScope,
        category_ids: &[Uuid],
    ) -> ForumResult<HashMap<Uuid, bool>> {
        if category_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let policies = storage
            .rows::<forum_category_policy::Entity>()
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
    storage: StorageScope,
    category_id: Uuid,
) -> ForumResult<()> {
    let exists = storage
        .rows::<forum_category::Entity>()
        .filter(forum_category::Column::Id.eq(category_id))
        .one(db)
        .await?;
    if exists.is_none() {
        return Err(ForumError::CategoryNotFound(category_id));
    }
    Ok(())
}
