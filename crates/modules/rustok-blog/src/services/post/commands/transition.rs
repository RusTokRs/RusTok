use super::*;

/// Applies a lifecycle transition. `published_at` is the first-publication
/// timestamp to persist; callers carry it over from the stored post unless the
/// post is being published for the first time. A scheduled publication also
/// requires the exact due timestamp observed by its scan; manual lifecycle
/// commands do not depend on a schedule.
pub(in crate::services::post) async fn apply_status_transition_in_tx(
    txn: &DatabaseTransaction,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
    expected_author_id: Uuid,
    expected_version: i32,
    expected_status: BlogPostStatus,
    next: BlogPostStatus,
    published_at: Option<chrono::DateTime<chrono::Utc>>,
    archived_at: Option<chrono::DateTime<chrono::Utc>>,
    expected_schedule: Option<chrono::DateTime<chrono::FixedOffset>>,
) -> BlogResult<()> {
    if !expected_status.can_transition_to(next) {
        return Err(BlogError::invalid_transition(expected_status, next));
    }

    let now = chrono::Utc::now();
    let mut update = blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::Status,
            sea_orm::sea_query::Expr::value(status_to_storage(next).to_string()),
        )
        .col_expr(
            blog_post::Column::PublishedAt,
            sea_orm::sea_query::Expr::value(published_at.map(|value| value.fixed_offset())),
        )
        .col_expr(
            blog_post::Column::ArchivedAt,
            sea_orm::sea_query::Expr::value(archived_at.map(|value| value.fixed_offset())),
        )
        .col_expr(
            blog_post::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now.fixed_offset()),
        )
        .col_expr(
            blog_post::Column::Version,
            sea_orm::sea_query::Expr::value(PostService::next_persisted_version(expected_version)?),
        );

    // Clear scheduled_at when publishing (whether manually or by scheduler)
    if next == BlogPostStatus::Published {
        update = update.col_expr(
            blog_post::Column::ScheduledAt,
            sea_orm::sea_query::Expr::value(Option::<chrono::DateTime<chrono::FixedOffset>>::None),
        );
    }

    if let Some(expected_schedule) = expected_schedule {
        update = update.filter(blog_post::Column::ScheduledAt.eq(expected_schedule));
    }

    let result = update
        .filter(blog_post::Column::Id.eq(post_id))
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::AuthorId.eq(expected_author_id))
        .filter(blog_post::Column::Status.eq(status_to_storage(expected_status)))
        .filter(blog_post::Column::Version.eq(expected_version))
        .exec(txn)
        .await
        .map_err(BlogError::from)?;

    if result.rows_affected != 1 {
        return Err(BlogError::conflict(
            "Blog post changed concurrently before lifecycle transition",
        ));
    }

    // A preview token authorizes a read of a *draft* only: `get_draft_preview` refuses to
    // serve any other status. A token row that outlived the draft state would still be a
    // live authorization the moment the post returned to draft (`unpublish`, `restore`),
    // so leaving the draft state revokes the post's tokens in the same transaction. The
    // delete is tenant- and post-scoped, and it is a no-op for a post that had no tokens.
    if next != BlogPostStatus::Draft {
        crate::services::preview_token::delete_post_preview_tokens_in_tx(txn, storage, post_id)
            .await?;
    }

    Ok(())
}
