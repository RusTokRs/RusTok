/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use sea_orm::{
    ColumnTrait, Condition, DatabaseTransaction, EntityTrait, ExprTrait, PaginatorTrait,
    QueryFilter, QuerySelect,
};
use uuid::Uuid;

use crate::entities::{blog_category, blog_post};
use crate::ports::taxonomy::{BlogCategoryDeleteCleanupPort, BlogTaxonomyPort};
use crate::{BlogError, BlogResult};

/// Blog-owned cleanup that participates in Taxonomy's canonical Category delete transaction.
///
/// The outer Taxonomy owner deletes the canonical term only after this cleanup succeeds. Blog
/// removes its membership row, compacts and replays sibling placement, publishes reindex evidence
/// and finally delegates to the host-owned capability cleanup (Flex in the server composition).
pub(in crate::services::category) struct BlogCategoryDeleteCleanup {
    blog_category_id: Uuid,
    actor_id: Option<Uuid>,
    event_bus: TransactionalEventBus,
    capability_cleanup: Arc<dyn BlogCategoryDeleteCleanupPort>,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
}

impl BlogCategoryDeleteCleanup {
    pub(crate) fn new(
        blog_category_id: Uuid,
        actor_id: Option<Uuid>,
        event_bus: TransactionalEventBus,
        capability_cleanup: Arc<dyn BlogCategoryDeleteCleanupPort>,
        taxonomy_port: Arc<dyn BlogTaxonomyPort>,
    ) -> Self {
        Self {
            blog_category_id,
            actor_id,
            event_bus,
            capability_cleanup,
            taxonomy_port,
        }
    }

    async fn cleanup_blog_membership_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        taxonomy_category_id: Uuid,
    ) -> BlogResult<()> {
        self.taxonomy_port
            .lock_category_hierarchy_writer_in_tx(txn, storage)
            .await?;

        if self.blog_category_id != taxonomy_category_id {
            return Err(BlogError::invariant(format!(
                "Blog category {} does not match delete target {}",
                self.blog_category_id, taxonomy_category_id
            )));
        }

        let category = blog_category::Entity::find_by_id(self.blog_category_id)
            .filter(storage.predicate::<blog_category::Entity>())
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or_else(|| BlogError::category_not_found(self.blog_category_id))?;

        self.taxonomy_port
            .delete_category_placement_and_compact_in_tx(txn, storage, self.blog_category_id)
            .await?;

        detach_category_from_posts_in_tx(txn, storage, self.blog_category_id).await?;

        let deleted = blog_category::Entity::delete_many()
            .filter(blog_category::Column::Id.eq(self.blog_category_id))
            .filter(storage.predicate::<blog_category::Entity>())
            .filter(blog_category::Column::Revision.eq(category.revision))
            .exec(txn)
            .await?;
        if deleted.rows_affected != 1 {
            return Err(BlogError::conflict(
                "blog category changed before deletion could commit",
            ));
        }

        self.event_bus
            .publish_bound_in_tx(
                txn,
                storage,
                self.actor_id,
                DomainEvent::ReindexRequested {
                    target_type: "blog".to_string(),
                    target_id: None,
                },
            )
            .await
            .map_err(BlogError::from)?;

        Ok(())
    }
}

#[async_trait]
impl BlogCategoryDeleteCleanupPort for BlogCategoryDeleteCleanup {
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
    ) -> Result<(), BlogError> {
        self.cleanup_blog_membership_in_tx(txn, storage, category_id)
            .await?;
        self.capability_cleanup
            .cleanup_in_tx(txn, storage, category_id)
            .await
    }
}

async fn detach_category_from_posts_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    category_id: Uuid,
) -> BlogResult<()> {
    let now = Utc::now();

    blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::CategoryId,
            sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
        )
        .col_expr(
            blog_post::Column::Version,
            sea_orm::sea_query::Expr::col(blog_post::Column::Version).add(1),
        )
        .col_expr(
            blog_post::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::CategoryId.eq(category_id))
        .filter(blog_post::Column::Version.gt(0))
        .filter(blog_post::Column::Version.ne(i32::MAX))
        .exec(txn)
        .await?;

    // Posts whose revision is already exhausted cannot be bumped — but they
    // cannot be CAS-edited either, so detaching them without a bump loses no
    // concurrency protection. Refusing here instead made the whole category
    // permanently undeletable because of a single exhausted post; the delete
    // still publishes the reindex event that repairs their search projection.
    blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::CategoryId,
            sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
        )
        .col_expr(
            blog_post::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now),
        )
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::CategoryId.eq(category_id))
        .filter(
            Condition::any()
                .add(blog_post::Column::Version.lte(0))
                .add(blog_post::Column::Version.eq(i32::MAX)),
        )
        .exec(txn)
        .await?;

    let remaining = storage
        .rows::<blog_post::Entity>()
        .filter(blog_post::Column::CategoryId.eq(category_id))
        .count(txn)
        .await?;

    if remaining != 0 {
        return Err(BlogError::invariant(format!(
            "Blog category {category_id} cannot be detached from {remaining} post(s) because their persisted version is invalid or exhausted",
        )));
    }

    Ok(())
}
