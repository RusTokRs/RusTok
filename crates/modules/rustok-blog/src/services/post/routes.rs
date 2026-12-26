//! Blog-owned public routes: redirects from retired or converted routes.
//!
//! Blog slugs are global, so a redirect source is locale-neutral and unique per
//! tenant. The canonical route of a post is derived from `blog_posts.slug` by
//! [`canonical_post_route`] and is never stored. Every change publishes the same
//! `CanonicalUrlChanged` / `UrlAliasPurged` events that SEO consumes.

use chrono::Utc;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use uuid::Uuid;

use super::{CANONICAL_POST_ROUTE_LOCALE, canonical_post_route};
use crate::entities::{blog_post, blog_post_route};
use crate::error::{BlogError, BlogResult};

/// Every Blog route starts with this prefix. Redirect sources must match it.
pub const BLOG_ROUTE_PREFIX: &str = "/modules/blog?";

/// `TargetDeleted.target_type` and `blog_post_routes.target_kind` value of a Blog post.
pub const BLOG_POST_TARGET_TYPE: &str = "blog_post";

/// Resolved redirect owned by Blog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogPostRedirect {
    pub target_kind: String,
    pub target_id: Uuid,
}

#[derive(Clone)]
pub struct BlogPostRouteOwner {
    event_bus: TransactionalEventBus,
}

impl BlogPostRouteOwner {
    pub fn new(event_bus: TransactionalEventBus) -> Self {
        Self { event_bus }
    }

    /// Looks up a redirect whose source is exactly `route`.
    pub async fn find_redirect<C: ConnectionTrait>(
        conn: &C,
        storage: rustok_api::StorageScope,
        route: &str,
    ) -> BlogResult<Option<BlogPostRedirect>> {
        let row = storage
            .rows::<blog_post_route::Entity>()
            .filter(blog_post_route::Column::SourceRoute.eq(route.to_string()))
            .one(conn)
            .await
            .map_err(BlogError::from)?;
        Ok(row.map(|row| BlogPostRedirect {
            target_kind: row.target_kind,
            target_id: row.target_id,
        }))
    }

    /// Looks up a live blog post ID by slug inside a connection/transaction.
    pub async fn find_live_post_by_slug<C: ConnectionTrait>(
        conn: &C,
        storage: rustok_api::StorageScope,
        slug: &str,
    ) -> BlogResult<Option<Uuid>> {
        if slug.trim().is_empty() {
            return Err(BlogError::validation("slug must not be empty"));
        }
        let post = storage
            .rows::<blog_post::Entity>()
            .filter(blog_post::Column::Slug.eq(slug))
            .one(conn)
            .await
            .map_err(BlogError::from)?;
        Ok(post.map(|p| p.id))
    }

    /// Looks up the canonical route of a live post by its target ID.
    pub async fn find_canonical_route_by_post_id<C: ConnectionTrait>(
        conn: &C,
        storage: rustok_api::StorageScope,
        post_id: Uuid,
    ) -> BlogResult<Option<String>> {
        if post_id.is_nil() {
            return Err(BlogError::validation("post_id must not be nil"));
        }
        let post = blog_post::Entity::find_by_id(post_id)
            .filter(storage.predicate::<blog_post::Entity>())
            .one(conn)
            .await
            .map_err(BlogError::from)?;
        Ok(post.map(|p| canonical_post_route(&p.slug)))
    }

    /// Frees the redirect held at the canonical route of `slug`, so a post can
    /// take that slug. Every released redirect is reported through
    /// `UrlAliasPurged`. Callers check slug uniqueness before they claim it.
    pub async fn release_slug_route_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        slug: &str,
    ) -> BlogResult<()> {
        let route = canonical_post_route(slug);
        let rows = storage
            .rows::<blog_post_route::Entity>()
            .filter(blog_post_route::Column::SourceRoute.eq(route.clone()))
            .all(txn)
            .await
            .map_err(BlogError::from)?;

        for row in rows {
            let deleted = blog_post_route::Entity::delete_many()
                .filter(storage.predicate::<blog_post_route::Entity>())
                .filter(blog_post_route::Column::SourceRoute.eq(row.source_route.clone()))
                .filter(blog_post_route::Column::TargetKind.eq(row.target_kind.clone()))
                .filter(blog_post_route::Column::TargetId.eq(row.target_id))
                .exec(txn)
                .await
                .map_err(BlogError::from)?;
            if deleted.rows_affected != 1 {
                return Err(BlogError::validation("Blog route changed concurrently"));
            }
            self.publish_purged(
                txn,
                storage,
                actor_id,
                &row.target_kind,
                row.target_id,
                vec![route.clone()],
            )
            .await?;
        }
        Ok(())
    }

    /// Records that `retired_route` (the previous slug of `post_id`) now
    /// redirects to the post's canonical route, and publishes the change.
    pub async fn redirect_retired_slug_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        post_id: Uuid,
        retired_slug: &str,
        current_slug: &str,
    ) -> BlogResult<()> {
        let retired_route = canonical_post_route(retired_slug);
        let canonical_route = canonical_post_route(current_slug);
        if retired_route == canonical_route {
            return Ok(());
        }
        let changed = self
            .upsert_redirect_in_tx(
                txn,
                storage,
                actor_id,
                &retired_route,
                BLOG_POST_TARGET_TYPE,
                post_id,
            )
            .await?;
        if changed {
            self.event_bus
                .publish_bound_in_tx(
                    txn,
                    storage,
                    actor_id,
                    DomainEvent::CanonicalUrlChanged {
                        target_id: post_id,
                        target_kind: BLOG_POST_TARGET_TYPE.to_string(),
                        locale: CANONICAL_POST_ROUTE_LOCALE.to_string(),
                        new_canonical_url: canonical_route,
                        old_urls: vec![retired_route],
                    },
                )
                .await
                .map_err(BlogError::from)?;
        }
        Ok(())
    }

    /// Records a redirect from a Blog source route to any target, for example a
    /// post demoted to a forum topic. `target_canonical_url` is the canonical
    /// route of the target in its own owner, and it is published with the change.
    pub async fn redirect_source_route_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        source_route: &str,
        target_kind: &str,
        target_id: Uuid,
        target_canonical_url: &str,
    ) -> BlogResult<()> {
        let changed = self
            .upsert_redirect_in_tx(txn, storage, actor_id, source_route, target_kind, target_id)
            .await?;
        if changed {
            self.event_bus
                .publish_bound_in_tx(
                    txn,
                    storage,
                    actor_id,
                    DomainEvent::CanonicalUrlChanged {
                        target_id,
                        target_kind: target_kind.to_string(),
                        locale: CANONICAL_POST_ROUTE_LOCALE.to_string(),
                        new_canonical_url: target_canonical_url.to_string(),
                        old_urls: vec![source_route.to_string()],
                    },
                )
                .await
                .map_err(BlogError::from)?;
        }
        Ok(())
    }

    /// Removes every redirect that points at a deleted or converted post and
    /// purges its canonical route. Used when the post leaves Blog through the
    /// canonical delete path, where the slug is still known.
    pub async fn remove_post_routes_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        post_id: Uuid,
        current_slug: &str,
    ) -> BlogResult<()> {
        let rows = Self::target_route_sources(txn, storage, post_id).await?;

        let mut urls = vec![canonical_post_route(current_slug)];
        urls.extend(rows);
        urls.sort();
        urls.dedup();

        Self::delete_target_routes_in_tx(txn, storage, post_id).await?;
        self.publish_purged(txn, storage, actor_id, BLOG_POST_TARGET_TYPE, post_id, urls)
            .await
    }

    /// Removes every stored Blog route that points at `target_id` and reports them
    /// through `UrlAliasPurged`. Used when the post disappears without its slug —
    /// a `TargetDeleted` delivery — so the derived canonical route is unknown and
    /// is not claimed as purged. Idempotent: a repeated call finds no rows,
    /// deletes nothing, and publishes nothing.
    pub async fn remove_target_routes_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        target_id: Uuid,
    ) -> BlogResult<u64> {
        self.remove_target_routes_up_to_in_tx(txn, storage, actor_id, target_id, u64::MAX)
            .await
    }

    /// Removes at most `max_routes` stored Blog routes that point at `target_id`
    /// and reports exactly the removed URLs through `UrlAliasPurged`.
    ///
    /// The route reconciliation sweep uses the bound to keep one iteration
    /// inside its documented removal limit: a target with more routes than the
    /// budget keeps the rest, and the next iteration removes them.
    pub async fn remove_target_routes_up_to_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        target_id: Uuid,
        max_routes: u64,
    ) -> BlogResult<u64> {
        if max_routes == 0 {
            return Ok(0);
        }

        let selected = Self::target_route_rows_in_tx(txn, storage, target_id, max_routes).await?;
        let mut urls = Vec::with_capacity(selected.len());
        for row in &selected {
            // A route may have been reassigned after the selection. Delete
            // only the binding we observed, never the replacement target.
            let result = blog_post_route::Entity::delete_many()
                .filter(storage.predicate::<blog_post_route::Entity>())
                .filter(blog_post_route::Column::SourceRoute.eq(row.source_route.clone()))
                .filter(blog_post_route::Column::TargetKind.eq(BLOG_POST_TARGET_TYPE))
                .filter(blog_post_route::Column::TargetId.eq(target_id))
                .exec(txn)
                .await
                .map_err(BlogError::from)?;
            if result.rows_affected == 1 {
                urls.push(row.source_route.clone());
            }
        }

        let removed = urls.len() as u64;
        self.publish_purged(
            txn,
            storage,
            actor_id,
            BLOG_POST_TARGET_TYPE,
            target_id,
            urls,
        )
        .await?;
        Ok(removed)
    }

    /// Source routes of this tenant that point at one Blog post.
    async fn target_route_sources(
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        target_id: Uuid,
    ) -> BlogResult<Vec<String>> {
        Ok(
            Self::target_route_rows_in_tx(txn, storage, target_id, u64::MAX)
                .await?
                .into_iter()
                .map(|row| row.source_route)
                .collect::<Vec<_>>(),
        )
    }

    /// Stored route rows of this tenant that point at one Blog post, ordered by
    /// source route so a bounded removal is deterministic.
    async fn target_route_rows_in_tx(
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        target_id: Uuid,
        max_routes: u64,
    ) -> BlogResult<Vec<blog_post_route::Model>> {
        let mut select = storage
            .rows::<blog_post_route::Entity>()
            .filter(blog_post_route::Column::TargetKind.eq(BLOG_POST_TARGET_TYPE))
            .filter(blog_post_route::Column::TargetId.eq(target_id))
            .order_by_asc(blog_post_route::Column::SourceRoute);
        if max_routes <= i64::MAX as u64 {
            select = select.limit(max_routes);
        }
        select.all(txn).await.map_err(BlogError::from)
    }

    async fn delete_target_routes_in_tx(
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        target_id: Uuid,
    ) -> BlogResult<u64> {
        let result = blog_post_route::Entity::delete_many()
            .filter(storage.predicate::<blog_post_route::Entity>())
            .filter(blog_post_route::Column::TargetKind.eq(BLOG_POST_TARGET_TYPE))
            .filter(blog_post_route::Column::TargetId.eq(target_id))
            .exec(txn)
            .await
            .map_err(BlogError::from)?;
        Ok(result.rows_affected)
    }

    async fn upsert_redirect_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        source_route: &str,
        target_kind: &str,
        target_id: Uuid,
    ) -> BlogResult<bool> {
        if !source_route.starts_with(BLOG_ROUTE_PREFIX) {
            return Err(BlogError::validation(format!(
                "Blog redirect source must start with `{BLOG_ROUTE_PREFIX}`"
            )));
        }
        if source_route.len() > 512 {
            return Err(BlogError::validation(
                "Blog redirect source must be <= 512 chars",
            ));
        }
        if target_kind == BLOG_POST_TARGET_TYPE {
            let target_exists = blog_post::Entity::find()
                .filter(blog_post::Column::Id.eq(target_id))
                .filter(storage.predicate::<blog_post::Entity>())
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(BlogError::from)?;
            if target_exists.is_none() {
                return Err(BlogError::PostNotFound(target_id));
            }
        }
        let now = Utc::now();
        let existing = storage
            .rows::<blog_post_route::Entity>()
            .filter(blog_post_route::Column::SourceRoute.eq(source_route.to_string()))
            .one(txn)
            .await
            .map_err(BlogError::from)?;

        match existing {
            Some(existing)
                if existing.target_kind == target_kind && existing.target_id == target_id =>
            {
                return Ok(false);
            }
            Some(existing) => {
                // The source route moves to a new target. The displaced target
                // loses this route, and that loss is published.
                self.publish_purged(
                    txn,
                    storage,
                    actor_id,
                    &existing.target_kind,
                    existing.target_id,
                    vec![source_route.to_string()],
                )
                .await?;
                let active = blog_post_route::ActiveModel {
                    target_kind: Set(target_kind.to_string()),
                    target_id: Set(target_id),
                    updated_at: Set(now.into()),
                    ..Default::default()
                };
                let changed = blog_post_route::Entity::update_many()
                    .set(active)
                    .filter(storage.predicate::<blog_post_route::Entity>())
                    .filter(blog_post_route::Column::SourceRoute.eq(source_route.to_string()))
                    .filter(blog_post_route::Column::TargetKind.eq(existing.target_kind))
                    .filter(blog_post_route::Column::TargetId.eq(existing.target_id))
                    .filter(blog_post_route::Column::UpdatedAt.eq(existing.updated_at))
                    .exec(txn)
                    .await?;
                if changed.rows_affected != 1 {
                    return Err(BlogError::validation("Blog route changed concurrently"));
                }
            }
            None => {
                storage
                    .insert_on::<blog_post_route::Entity>(
                        txn,
                        [blog_post_route::Model {
                            source_route: source_route.to_string(),
                            target_kind: target_kind.to_string(),
                            target_id,
                            created_at: now.into(),
                            updated_at: now.into(),
                        }],
                    )
                    .await
                    .map_err(BlogError::from)?;
            }
        }
        Ok(true)
    }

    async fn publish_purged(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        target_kind: &str,
        target_id: Uuid,
        urls: Vec<String>,
    ) -> BlogResult<()> {
        if urls.is_empty() {
            return Ok(());
        }
        self.event_bus
            .publish_bound_in_tx(
                txn,
                storage,
                actor_id,
                DomainEvent::UrlAliasPurged {
                    target_id,
                    target_kind: target_kind.to_string(),
                    locale: CANONICAL_POST_ROUTE_LOCALE.to_string(),
                    urls,
                },
            )
            .await
            .map_err(BlogError::from)?;
        Ok(())
    }
}
