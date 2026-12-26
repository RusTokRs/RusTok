use chrono::Utc;
use rustok_blog::ports::{BlogTaxonomyPort, load_post_tag_names_in_tx};
use rustok_blog::{
    DemotedPostTranslationRecord, delete_demoted_post_in_tx, load_post_for_demotion_in_tx,
};
use rustok_comments::{comment, comment_thread};
use rustok_content::{
    ContentError, ContentResult, DemotePostToTopicInput, DemotePostToTopicOutput,
    resolve_by_locale_with_fallback,
};
use rustok_forum::{TopicStatus, forum_topic, forum_topic_translation};
use rustok_taxonomy::TaxonomyService;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QueryOrder,
};
use uuid::Uuid;

use crate::bridge::OwnerRoutes;
use crate::bridge::helpers::{
    adjust_forum_category_counters_in_tx, ensure_forum_category_exists_in_tx, normalize_locale,
    refresh_forum_topic_stats_in_tx, resequence_forum_topic_replies_in_tx,
};
use crate::bridge::tags::sync_forum_tags_for_topic_in_tx;
use rustok_forum::services::topic_routes::forum_topic_route;

pub(crate) async fn demote_post_to_topic(
    taxonomy: &TaxonomyService,
    blog_taxonomy: &dyn BlogTaxonomyPort,
    routes: &OwnerRoutes,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    input: &DemotePostToTopicInput,
) -> ContentResult<DemotePostToTopicOutput> {
    if tenant_id.is_nil() {
        return Err(ContentError::validation("tenant_id must not be nil"));
    }
    if input.post_id.is_nil() {
        return Err(ContentError::validation("post_id must not be nil"));
    }
    if input.forum_category_id.is_nil() {
        return Err(ContentError::validation(
            "forum_category_id must not be nil",
        ));
    }
    if let Some(actor_id) = actor_id
        && actor_id.is_nil()
    {
        return Err(ContentError::validation("actor_id must not be nil"));
    }
    let requested_locale = normalize_locale(&input.locale)?;
    let storage = rustok_api::StorageScope::try_from(tenant_id)
        .map_err(|_| ContentError::validation("Invalid Blog storage binding"))?;
    rustok_blog::ports::lock_tag_attachments_writer_in_tx(txn, storage)
        .await
        .map_err(crate::errors::blog_error_to_content_error)?;
    ensure_forum_category_exists_in_tx(txn, tenant_id, input.forum_category_id).await?;
    let post = load_post_for_demotion_in_tx(txn, storage, input.post_id)
        .await
        .map_err(crate::errors::blog_error_to_content_error)?;
    let translations = &post.translations;
    let resolved = resolve_post_translation(translations, &requested_locale)?;
    let tag_names = load_post_tag_names_in_tx(
        blog_taxonomy,
        txn,
        storage,
        post.id,
        &resolved.effective_locale,
    )
    .await
    .map_err(crate::errors::blog_error_to_content_error)?;
    for translation in translations {
        rustok_content::richtext::parse_json(
            &translation.body,
            rustok_content::richtext::RichTextProfile::Discussion,
        )
        .map_err(|_| {
            ContentError::validation(
                "Blog post content must be discussion-compatible richtext before demotion to Forum",
            )
        })?;
    }

    let topic_id = Uuid::new_v4();
    let comment_records = load_comment_records_for_post_in_tx(txn, tenant_id, post.id).await?;
    move_comments_to_forum_replies_in_tx(txn, tenant_id, topic_id, &comment_records).await?;

    let now = Utc::now();
    let topic_status_value = forum_status_for_blog_status(&post.status)?;

    forum_topic::ActiveModel {
        id: Set(topic_id),
        tenant_id: Set(tenant_id),
        category_id: Set(input.forum_category_id),
        author_id: Set(Some(post.author_id)),
        status: Set(topic_status_value),
        metadata: Set(serde_json::json!({
            "orchestration": {
                "source_type": "blog_post",
                "source_id": post.id,
                "source_category_id": post.category_id,
            }
        })),
        is_pinned: Set(false),
        is_locked: Set(false),
        reply_count: Set(0),
        created_at: Set(post.created_at.into()),
        updated_at: Set(now.into()),
        last_reply_at: Set(None),
    }
    .insert(txn)
    .await?;

    for translation in translations {
        forum_topic_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            topic_id: Set(topic_id),
            tenant_id: Set(tenant_id),
            locale: Set(translation.locale.clone()),
            title: Set(translation.title.clone()),
            slug: Set(Some(post.slug.clone())),
            body: Set(translation.body.clone()),
            created_at: Set(translation.created_at.into()),
            updated_at: Set(translation.updated_at.into()),
        }
        .insert(txn)
        .await?;
    }

    sync_forum_tags_for_topic_in_tx(
        taxonomy,
        txn,
        tenant_id,
        topic_id,
        &tag_names,
        &resolved.effective_locale,
    )
    .await?;

    resequence_forum_topic_replies_in_tx(txn, tenant_id, topic_id).await?;
    refresh_forum_topic_stats_in_tx(txn, tenant_id, topic_id).await?;
    adjust_forum_category_counters_in_tx(
        txn,
        tenant_id,
        input.forum_category_id,
        1,
        comment_records.len() as i32,
    )
    .await?;

    delete_comments_for_post_in_tx(txn, tenant_id, post.id).await?;
    delete_demoted_post_in_tx(
        &routes.events,
        blog_taxonomy,
        txn,
        storage,
        post.id,
        actor_id,
    )
    .await
    .map_err(crate::errors::blog_error_to_content_error)?;

    // Blog's typed delete command has already purged its aliases before removing
    // the source row. Remove Forum aliases to the former Blog target, then claim
    // the canonical Blog route for the newly-created Forum topic.
    routes
        .forum
        .remove_redirects_to_target_in_tx(txn, tenant_id, actor_id, "blog_post", post.id)
        .await
        .map_err(crate::errors::forum_error_to_content_error)?;
    routes
        .blog
        .redirect_source_route_in_tx(
            txn,
            storage,
            actor_id,
            &rustok_blog::canonical_post_route(&post.slug),
            "forum_topic",
            topic_id,
            &forum_topic_route(topic_id),
        )
        .await
        .map_err(crate::errors::blog_error_to_content_error)?;

    Ok(DemotePostToTopicOutput {
        post_id: post.id,
        topic_id,
        moved_comments: comment_records.len() as u64,
        effective_locale: resolved.effective_locale,
    })
}

pub(crate) fn resolve_post_translation<'a>(
    translations: &'a [DemotedPostTranslationRecord],
    locale: &str,
) -> ContentResult<rustok_content::ResolvedLocale<'a, DemotedPostTranslationRecord>> {
    if translations.is_empty() {
        return Err(ContentError::translation_not_found(Uuid::nil(), locale));
    }
    Ok(resolve_by_locale_with_fallback(
        translations,
        locale,
        None,
        |translation| translation.locale.as_str(),
    ))
}

pub(crate) async fn load_comment_records_for_post_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    post_id: Uuid,
) -> ContentResult<Vec<comment::Model>> {
    if tenant_id.is_nil() {
        return Err(ContentError::validation("tenant_id must not be nil"));
    }
    if post_id.is_nil() {
        return Err(ContentError::validation("post_id must not be nil"));
    }
    let thread = comment_thread::Entity::find()
        .filter(comment_thread::Column::TenantId.eq(tenant_id))
        .filter(comment_thread::Column::TargetType.eq("blog_post"))
        .filter(comment_thread::Column::TargetId.eq(post_id))
        .one(txn)
        .await?;
    let Some(thread) = thread else {
        return Ok(Vec::new());
    };

    let comments = comment::Entity::find()
        .filter(comment::Column::TenantId.eq(tenant_id))
        .filter(comment::Column::ThreadId.eq(thread.id))
        .order_by_asc(comment::Column::Position)
        .all(txn)
        .await?;
    if comments.is_empty() {
        return Ok(Vec::new());
    }

    Ok(comments.into_iter().collect())
}

pub(crate) async fn move_comments_to_forum_replies_in_tx(
    _txn: &DatabaseTransaction,
    _tenant_id: Uuid,
    _topic_id: Uuid,
    comment_records: &[comment::Model],
) -> ContentResult<()> {
    if comment_records.is_empty() {
        return Ok(());
    }

    Err(ContentError::validation(
        "Blog posts with comments cannot be demoted until Forum uses the canonical richtext contract",
    ))
}

pub(crate) async fn delete_comments_for_post_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    post_id: Uuid,
) -> ContentResult<()> {
    if tenant_id.is_nil() {
        return Err(ContentError::validation("tenant_id must not be nil"));
    }
    if post_id.is_nil() {
        return Err(ContentError::validation("post_id must not be nil"));
    }
    let thread = comment_thread::Entity::find()
        .filter(comment_thread::Column::TenantId.eq(tenant_id))
        .filter(comment_thread::Column::TargetType.eq("blog_post"))
        .filter(comment_thread::Column::TargetId.eq(post_id))
        .one(txn)
        .await?;
    if let Some(thread) = thread {
        comment_thread::Entity::delete_many()
            .filter(comment_thread::Column::TenantId.eq(tenant_id))
            .filter(comment_thread::Column::Id.eq(thread.id))
            .exec(txn)
            .await?;
    }
    Ok(())
}

fn forum_status_for_blog_status(status: &str) -> ContentResult<TopicStatus> {
    match status {
        "published" => Ok(TopicStatus::Open),
        "archived" => Ok(TopicStatus::Archived),
        "draft" => Err(ContentError::validation(
            "Draft Blog posts cannot be demoted to Forum because Forum has no draft state; publish or archive the post first",
        )),
        _ => Err(ContentError::validation(
            "Unsupported Blog post status for Forum demotion",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::forum_status_for_blog_status;
    use rustok_forum::TopicStatus;

    #[test]
    fn published_blog_posts_demote_to_open_topics() {
        assert!(matches!(
            forum_status_for_blog_status("published"),
            Ok(TopicStatus::Open)
        ));
    }

    #[test]
    fn archived_blog_posts_remain_archived_after_demotion() {
        assert!(matches!(
            forum_status_for_blog_status("archived"),
            Ok(TopicStatus::Archived)
        ));
    }

    #[test]
    fn draft_blog_posts_cannot_become_public_forum_topics() {
        assert!(forum_status_for_blog_status("draft").is_err());
    }

    #[test]
    fn unknown_blog_statuses_fail_closed() {
        assert!(forum_status_for_blog_status("unknown").is_err());
    }
}
