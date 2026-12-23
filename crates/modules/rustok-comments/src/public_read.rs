use std::collections::HashMap;

use rustok_api::locale::{normalize_locale_code, resolve_by_locale_with_fallback};
use sea_orm::{
    AccessMode, ColumnTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait,
    IsolationLevel, PaginatorTrait, QueryFilter, QueryOrder, TransactionTrait,
};
use uuid::Uuid;

use crate::dto::{CommentListItem, ListCommentsFilter};
use crate::entities::status::StoredCommentStatus;
use crate::entities::{comment, comment_body, comment_thread};
use crate::error::{CommentsError, CommentsResult};
use crate::richtext::project_comment_body;

const MAX_PUBLIC_COMMENTS_PER_PAGE: u64 = 100;

/// SeaORM multiplies page index by page size before sending the SQL OFFSET.
pub(crate) fn checked_page_index(page: u64, per_page: u64) -> CommentsResult<u64> {
    let page_index = page.saturating_sub(1);
    let max_sql_integer = i64::MAX as u64;
    if per_page > max_sql_integer
        || page_index
            .checked_mul(per_page)
            .is_none_or(|offset| offset > max_sql_integer)
    {
        return Err(CommentsError::Validation(
            "Comment pagination exceeds the supported range".to_string(),
        ));
    }
    Ok(page_index)
}

/// All comment page readers use one owner-local snapshot for rows and bodies.
pub(crate) async fn begin_comment_read_snapshot(
    db: &DatabaseConnection,
) -> CommentsResult<DatabaseTransaction> {
    let txn = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?
        }
        DbBackend::Sqlite => db.begin().await?,
        backend => {
            return Err(CommentsError::Database(sea_orm::DbErr::Custom(format!(
                "Unsupported Comments snapshot backend: {backend:?}"
            ))));
        }
    };
    Ok(txn)
}

/// Public owner-side projection for a comment thread.
///
/// This path intentionally bypasses caller RBAC conversion and applies the
/// public visibility invariant in the owner query itself: only approved,
/// non-deleted comments can leave the Comments bounded context.
pub(crate) async fn list_public_comments_for_target(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    target_type: &str,
    target_id: Uuid,
    filter: ListCommentsFilter,
    fallback_locale: Option<&str>,
) -> CommentsResult<(Vec<CommentListItem>, u64)> {
    if tenant_id.is_nil() {
        return Err(CommentsError::Validation(
            "tenant_id cannot be nil".to_string(),
        ));
    }
    if target_type.trim().is_empty() {
        return Err(CommentsError::Validation(
            "target_type cannot be empty".to_string(),
        ));
    }
    if target_id.is_nil() {
        return Err(CommentsError::Validation(
            "target_id cannot be nil".to_string(),
        ));
    }
    let requested_locale = normalize_locale(&filter.locale)?;
    let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

    let per_page = filter.per_page.clamp(1, MAX_PUBLIC_COMMENTS_PER_PAGE);
    let page_index = checked_page_index(filter.page, per_page)?;

    // A public page is an owner-local read, not an event projection. Read
    // membership, count and bodies at one database snapshot. PostgreSQL's
    // default READ COMMITTED would otherwise take a new snapshot per query;
    // SQLite's ordinary read transaction already provides a stable snapshot.
    let txn = begin_comment_read_snapshot(db).await?;

    let Some(thread) = comment_thread::Entity::find()
        .filter(comment_thread::Column::TenantId.eq(tenant_id))
        .filter(comment_thread::Column::TargetType.eq(target_type))
        .filter(comment_thread::Column::TargetId.eq(target_id))
        .one(&txn)
        .await?
    else {
        txn.commit().await?;
        return Ok((Vec::new(), 0));
    };

    let paginator = comment::Entity::find()
        .filter(comment::Column::TenantId.eq(tenant_id))
        .filter(comment::Column::ThreadId.eq(thread.id))
        .filter(comment::Column::DeletedAt.is_null())
        .filter(comment::Column::Status.eq(StoredCommentStatus::Approved))
        .order_by_asc(comment::Column::Position)
        .paginate(&txn, per_page);

    let comments = paginator.fetch_page(page_index).await?;
    // A short first page is already the complete result. Avoid a separate
    // COUNT for small or empty discussions. An empty later page is not proof
    // that the thread is empty.
    let total = if page_index == 0 && (comments.len() as u64) < per_page {
        comments.len() as u64
    } else {
        paginator.num_items().await?
    };
    let comment_ids = comments.iter().map(|item| item.id).collect::<Vec<_>>();

    let mut bodies_by_comment: HashMap<Uuid, Vec<comment_body::Model>> = HashMap::new();
    if !comment_ids.is_empty() {
        for body in comment_body::Entity::find()
            .filter(comment_body::Column::CommentId.is_in(comment_ids))
            .all(&txn)
            .await?
        {
            bodies_by_comment
                .entry(body.comment_id)
                .or_default()
                .push(body);
        }
    }

    // Release the database snapshot before CPU-only rich-text projection.
    txn.commit().await?;

    let items = comments
        .into_iter()
        .map(|item| {
            let resolved = resolve_body(
                bodies_by_comment.remove(&item.id).unwrap_or_default(),
                requested_locale.as_str(),
                fallback_locale.as_deref(),
            )?;
            let projection = project_comment_body(&resolved.body)?;
            let body_preview = projection.plain_text.chars().take(200).collect();

            Ok(CommentListItem {
                id: item.id,
                revision: item.revision,
                thread_id: item.thread_id,
                target_type: thread.target_type.clone(),
                target_id: thread.target_id,
                requested_locale: requested_locale.clone(),
                effective_locale: resolved.effective_locale,
                author_id: item.author_id,
                parent_comment_id: item.parent_comment_id,
                body_preview,
                status: item.status.into(),
                position: item.position,
                created_at: item.created_at.to_rfc3339(),
            })
        })
        .collect::<CommentsResult<Vec<_>>>()?;

    Ok((items, total))
}

fn normalize_locale(locale: &str) -> CommentsResult<String> {
    normalize_locale_code(locale)
        .ok_or_else(|| CommentsError::Validation("Invalid locale".to_string()))
}

struct ResolvedBody {
    effective_locale: String,
    body: String,
}

fn resolve_body(
    bodies: Vec<comment_body::Model>,
    requested_locale: &str,
    fallback_locale: Option<&str>,
) -> CommentsResult<ResolvedBody> {
    if bodies.is_empty() {
        return Err(CommentsError::Validation(
            "Comment body payload is missing".to_string(),
        ));
    }

    let resolved =
        resolve_by_locale_with_fallback(&bodies, requested_locale, fallback_locale, |body| {
            body.locale.as_str()
        });
    let chosen = resolved.item.cloned().unwrap_or_else(|| bodies[0].clone());

    Ok(ResolvedBody {
        effective_locale: resolved.effective_locale,
        body: chosen.body,
    })
}
