use super::*;

impl PostService {
    /// Pin a post to the top of public listings.
    /// Only published posts can be pinned.
    #[instrument(skip(self, security))]
    pub async fn pin_post(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        security: SecurityContext,
    ) -> BlogResult<()> {
        self.set_pinned(tenant_id, post_id, security, true).await
    }

    /// Unpin a post from the top of public listings.
    #[instrument(skip(self, security))]
    pub async fn unpin_post(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        security: SecurityContext,
    ) -> BlogResult<()> {
        self.set_pinned(tenant_id, post_id, security, false).await
    }

    /// The one write path of Blog pin state.
    ///
    /// Pin state is presentation state owned by this command, not part of the post
    /// revision: `CreatePostInput`/`UpdatePostInput` cannot set it. This is the
    /// only writer of the flag/timestamp pair. PostgreSQL row locking plus
    /// prior-state compare-and-set predicates on both database profiles prevent
    /// concurrent pin changes from overwriting one another.
    ///
    /// `version` and the search projection are intentionally untouched: the public
    /// ordering reads `is_pinned`/`pinned_at` from the post row, and the Blog Search
    /// document payload does not project pin state. A pin therefore changes listing
    /// order only, and the module documents that boundary in `README.md`. Pin state
    /// also survives lifecycle transitions: archiving a pinned post keeps the pin
    /// until it is explicitly released (`unpin` stays available for every status),
    /// which the lifecycle regression tests pin down.
    ///
    /// The statement names the three pin columns instead of saving the read entity
    /// back. A whole-entity write would carry every column of `blog_posts` — including
    /// `status`, `published_at`, `archived_at`, `scheduled_at` and `version` — so pin
    /// state could only stay out of the lifecycle by relying on the values it had just
    /// read. Writing `is_pinned`/`pinned_at`/`updated_at` explicitly makes the
    /// lifecycle columns out of reach for this command by construction, including for
    /// any writer that reaches this path with a stale pin-state snapshot.
    async fn set_pinned(
        &self,
        tenant_id: Uuid,
        post_id: Uuid,
        security: SecurityContext,
        pinned: bool,
    ) -> BlogResult<()> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if post_id.is_nil() {
            return Err(BlogError::validation("Post ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogPosts, Action::Update)?;
        let preflight = self.find_post(tenant_id, post_id).await?;
        enforce_owned_scope(
            &security,
            Resource::BlogPosts,
            Action::Update,
            preflight.author_id,
        )?;

        let txn = self.db.begin().await.map_err(BlogError::from)?;
        let post = Self::lock_post_in_tx(&txn, tenant_id, post_id).await?;
        enforce_owned_scope(
            &security,
            Resource::BlogPosts,
            Action::Update,
            post.author_id,
        )?;
        validate_persisted_pin_state(post.is_pinned, post.pinned_at.is_some())?;

        // Repeating the same pin command must not move the post to the top
        // again or churn updated_at. The conditional self-update is the
        // SQLite write fence; PostgreSQL additionally holds the row lock.
        if post.is_pinned == pinned {
            Self::confirm_pin_state_in_tx(&txn, tenant_id, &post).await?;
            txn.commit().await.map_err(BlogError::from)?;
            return Ok(());
        }
        if pinned {
            validate_pin_target(storage_to_status(&post.status)?)?;
        }

        let now = chrono::Utc::now();
        let pinned_at: Option<chrono::DateTime<chrono::FixedOffset>> =
            pinned.then(|| now.fixed_offset());
        let mut update = blog_post::Entity::update_many()
            .col_expr(
                blog_post::Column::IsPinned,
                sea_orm::sea_query::Expr::value(pinned),
            )
            .col_expr(
                blog_post::Column::PinnedAt,
                sea_orm::sea_query::Expr::value(pinned_at),
            )
            .col_expr(
                blog_post::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now.fixed_offset()),
            )
            .filter(blog_post::Column::Id.eq(post_id))
            .filter(blog_post::Column::TenantId.eq(tenant_id))
            .filter(blog_post::Column::AuthorId.eq(post.author_id))
            .filter(blog_post::Column::Version.eq(post.version))
            .filter(blog_post::Column::IsPinned.eq(post.is_pinned));
        if let Some(previous_pinned_at) = post.pinned_at.as_ref() {
            update = update.filter(blog_post::Column::PinnedAt.eq(previous_pinned_at.clone()));
        } else {
            update = update.filter(blog_post::Column::PinnedAt.is_null());
        }
        if pinned {
            update = update.filter(
                blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Published)),
            );
        }

        let result = update.exec(&txn).await.map_err(BlogError::from)?;
        if result.rows_affected != 1 {
            return Err(BlogError::conflict(
                "Blog post pin state changed concurrently before it could be written",
            ));
        }

        txn.commit().await.map_err(BlogError::from)?;
        Ok(())
    }
}

/// Confirms a pin no-op against the exact previous presentation state. Unlike
/// a post revision, pin state is intentionally independent of version, so
/// the compare-and-set includes both pin columns and the author identity.
pub(super) async fn confirm_pin_state_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    post: &blog_post::Model,
) -> BlogResult<()> {
    let mut confirm = blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::IsPinned,
            sea_orm::sea_query::Expr::col(blog_post::Column::IsPinned),
        )
        .filter(blog_post::Column::Id.eq(post.id))
        .filter(blog_post::Column::TenantId.eq(tenant_id))
        .filter(blog_post::Column::AuthorId.eq(post.author_id))
        .filter(blog_post::Column::IsPinned.eq(post.is_pinned));
    if let Some(previous_pinned_at) = post.pinned_at.as_ref() {
        confirm = confirm.filter(blog_post::Column::PinnedAt.eq(previous_pinned_at.clone()));
    } else {
        confirm = confirm.filter(blog_post::Column::PinnedAt.is_null());
    }

    let result = confirm.exec(txn).await.map_err(BlogError::from)?;
    if result.rows_affected != 1 {
        return Err(BlogError::conflict(
            "Blog post pin state changed concurrently before the no-op could be confirmed",
        ));
    }
    Ok(())
}

fn validate_persisted_pin_state(is_pinned: bool, has_pinned_at: bool) -> BlogResult<()> {
    if is_pinned == has_pinned_at {
        Ok(())
    } else {
        Err(BlogError::invariant(
            "Blog post pin flag and timestamp are inconsistent",
        ))
    }
}

/// Only published posts can be pinned. Unpinning stays available for every status so
/// an archived post can always be released from the pinned block.
pub(crate) fn validate_pin_target(status: BlogPostStatus) -> BlogResult<()> {
    if status == BlogPostStatus::Published {
        Ok(())
    } else {
        Err(BlogError::validation("Only published posts can be pinned"))
    }
}

#[cfg(test)]
mod pin_tests {
    use super::validate_pin_target;
    use crate::state_machine::BlogPostStatus;

    #[test]
    fn only_published_posts_can_be_pinned() {
        assert!(validate_pin_target(BlogPostStatus::Published).is_ok());
        assert!(validate_pin_target(BlogPostStatus::Draft).is_err());
        assert!(validate_pin_target(BlogPostStatus::Archived).is_err());
    }

    #[test]
    fn persisted_pin_flag_and_timestamp_must_agree() {
        assert!(super::validate_persisted_pin_state(false, false).is_ok());
        assert!(super::validate_persisted_pin_state(true, true).is_ok());
        assert!(super::validate_persisted_pin_state(false, true).is_err());
        assert!(super::validate_persisted_pin_state(true, false).is_err());
    }
}
