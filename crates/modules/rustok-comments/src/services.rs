use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, JoinType,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, RelationTrait, Set, TransactionTrait,
};
use std::{collections::HashMap, time::Instant};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::locale::{normalize_locale_code, resolve_by_locale_with_fallback};
use rustok_api::{Action, Resource, StorageScope};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{PermissionScope, SecurityActorKind, SecurityContext};
use rustok_events::DomainEvent;
use rustok_telemetry::metrics;

use crate::dto::{
    CommentListItem, CommentRecord, CommentThreadDetail, CommentThreadSummary, CreateCommentInput,
    ListCommentsFilter, UpdateCommentInput,
};
use crate::entities::{comment, comment_body, comment_thread};
use crate::error::{CommentsError, CommentsResult};
use crate::public_read::checked_page_index;
use crate::richtext::{project_comment_body, serialize_comment_body};

pub struct CommentsService {
    db: DatabaseConnection,
    event_bus: Option<TransactionalEventBus>,
}

impl std::fmt::Debug for CommentsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommentsService")
            .field("has_event_bus", &self.event_bus.is_some())
            .finish()
    }
}

/// Persisted with a successful delete receipt, even after target cleanup.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct DeletedCommentReceipt {
    pub(crate) comment_id: Uuid,
    pub(crate) target_type: String,
    pub(crate) target_id: Uuid,
    pub(crate) author_id: Uuid,
}

struct CommentEventContext {
    storage: StorageScope,
    actor_id: Option<Uuid>,
    comment_id: Uuid,
    target_type: String,
    target_id: Uuid,
    author_id: Uuid,
}

async fn write_locked_comment(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    current: &comment::Model,
    changes: comment::ActiveModel,
) -> CommentsResult<()> {
    let updated = comment::Entity::update_many()
        .set(changes)
        .filter(storage.predicate::<comment::Entity>())
        .filter(comment::Column::Id.eq(current.id))
        .filter(comment::Column::Revision.eq(current.revision))
        .filter(comment::Column::DeletedAt.is_null())
        .exec(txn)
        .await?;
    check_one_write(
        updated.rows_affected,
        "Comment revision write lost its locked row",
    )
}

fn check_one_write(rows_affected: u64, message: &'static str) -> CommentsResult<()> {
    if rows_affected != 1 {
        return Err(sea_orm::DbErr::Custom(message.into()).into());
    }
    Ok(())
}

const MODULE: &str = "comments";
const LIBRARY_PATH: &str = "library";

/// Revisions are owner state, never timestamps or caller-supplied sequence
/// numbers. Every mutation allocates its successor while holding the comment
/// row lock. An exhausted or corrupt revision must abort the transaction.
fn next_comment_revision(current: i64) -> CommentsResult<i64> {
    if current <= 0 {
        return Err(sea_orm::DbErr::Custom("Invalid stored comment revision".into()).into());
    }
    current
        .checked_add(1)
        .ok_or_else(|| sea_orm::DbErr::Custom("Comment revision exhausted".into()).into())
}

/// Check a caller's precondition against locked owner state, even for no-ops.
fn require_comment_revision(expected: i64, actual: i64) -> CommentsResult<()> {
    if expected <= 0 {
        return Err(CommentsError::Validation(
            "Expected comment revision must be positive".into(),
        ));
    }
    if actual <= 0 {
        return Err(sea_orm::DbErr::Custom("Invalid stored comment revision".into()).into());
    }
    if expected != actual {
        return Err(CommentsError::StaleRevision { expected, actual });
    }
    Ok(())
}

#[cfg(test)]
fn test_document(text: &str) -> rustok_api::RichTextDocument {
    serde_json::from_value(serde_json::json!({
        "type": "doc",
        "content": [{
            "type": "paragraph",
            "content": [{"type": "text", "text": text}]
        }]
    }))
    .expect("test richtext document")
}

#[cfg(test)]
fn test_body_json(text: &str) -> String {
    serialize_comment_body(test_document(text)).expect("test richtext must serialize")
}

#[cfg(test)]
mod locale_fallback_tests {
    use super::*;

    #[test]
    fn resolve_body_uses_platform_fallback_before_first_available() {
        let now = Utc::now().into();
        let resolved = resolve_body(
            vec![
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "de".to_string(),
                    body: test_body_json("Hallo"),
                    created_at: now,
                    updated_at: now,
                },
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                    body: test_body_json("Hello"),
                    created_at: now,
                    updated_at: now,
                },
            ],
            "ru",
            None,
        )
        .expect("body should resolve");

        assert_eq!(resolved.effective_locale, "en");
        assert_eq!(resolved.body, test_body_json("Hello"));
    }

    #[test]
    fn resolve_body_normalizes_explicit_fallback_locale() {
        let now = Utc::now().into();
        let resolved = resolve_body(
            vec![
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "en-us".to_string(),
                    body: test_body_json("Hello"),
                    created_at: now,
                    updated_at: now,
                },
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "de".to_string(),
                    body: test_body_json("Hallo"),
                    created_at: now,
                    updated_at: now,
                },
            ],
            "fr-fr",
            Some("EN_us"),
        )
        .expect("body should resolve");

        assert_eq!(resolved.effective_locale, "en-US");
        assert_eq!(resolved.body, test_body_json("Hello"));
    }
}

#[cfg(test)]
use sea_orm::Database;

impl CommentsService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            event_bus: None,
        }
    }

    pub fn with_event_bus(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus: Some(event_bus),
        }
    }

    /// Remove an empty thread in the caller's admitted content conversion.
    /// Returns false when any comment history prevents conversion.
    pub async fn remove_empty_thread_for_conversion_in_tx(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        target_type: &str,
        target_id: Uuid,
    ) -> CommentsResult<bool> {
        use sea_orm::ConnectionTrait;
        use sea_orm::sea_query::Expr;

        if target_id.is_nil() || target_type.is_empty() {
            return Err(CommentsError::Validation(
                "Invalid comment target".to_owned(),
            ));
        }
        let target_type = comment_thread::Column::TargetType.eq(target_type);
        let target_id = comment_thread::Column::TargetId.eq(target_id);
        if txn.get_database_backend() == sea_orm::DbBackend::Sqlite {
            comment_thread::Entity::update_many()
                .col_expr(
                    comment_thread::Column::UpdatedAt,
                    Expr::col(comment_thread::Column::UpdatedAt),
                )
                .filter(storage.predicate::<comment_thread::Entity>())
                .filter(target_type.clone())
                .filter(target_id.clone())
                .exec(txn)
                .await?;
        }
        let Some(thread) = storage
            .rows::<comment_thread::Entity>()
            .filter(target_type)
            .filter(target_id)
            .lock_exclusive()
            .one(txn)
            .await?
        else {
            return Ok(true);
        };
        if storage
            .rows::<comment::Entity>()
            .filter(comment::Column::ThreadId.eq(thread.id))
            .select_only()
            .column(comment::Column::Id)
            .into_tuple::<Uuid>()
            .one(txn)
            .await?
            .is_some()
        {
            return Ok(false);
        }
        let removed = comment_thread::Entity::delete_many()
            .filter(storage.predicate::<comment_thread::Entity>())
            .filter(comment_thread::Column::Id.eq(thread.id))
            .exec(txn)
            .await?;
        if removed.rows_affected != 1 {
            return Err(
                sea_orm::DbErr::Custom("Conversion lost the locked comment thread".into()).into(),
            );
        }
        Ok(true)
    }

    #[instrument(skip(self, security, input), fields(storage = ?storage, target_type = %input.target_type, target_id = %input.target_id))]
    pub async fn create_comment(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        input: CreateCommentInput,
    ) -> CommentsResult<CommentRecord> {
        record_entrypoint("create_comment");
        let started = Instant::now();
        let result = async {
            let txn = self.db.begin().await?;
            let record = self
                .create_comment_record_in_tx(&txn, storage, security, input)
                .await?;
            txn.commit().await?;
            Ok(record)
        }
        .await;
        record_operation_result("comments.create_comment", started, &result);
        result
    }

    #[instrument(skip(self, txn, security, input), fields(storage = ?storage, target_type = %input.target_type, target_id = %input.target_id))]
    pub(crate) async fn create_comment_record_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        input: CreateCommentInput,
    ) -> CommentsResult<CommentRecord> {
        let locale = input.locale.clone();
        let comment_id = self
            .create_comment_in_tx(txn, storage, security, input)
            .await?;
        self.get_comment_record_in_tx(txn, storage, comment_id, &locale, None)
            .await
    }

    #[instrument(skip(self, txn, security, input), fields(storage = ?storage, target_type = %input.target_type, target_id = %input.target_id))]
    pub async fn create_comment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        input: CreateCommentInput,
    ) -> CommentsResult<Uuid> {
        if input.target_type.trim().is_empty() {
            return Err(CommentsError::Validation(
                "target_type cannot be empty".to_string(),
            ));
        }
        if input.target_id.is_nil() {
            return Err(CommentsError::Validation(
                "target_id cannot be nil".to_string(),
            ));
        }
        if input.parent_comment_id.is_some_and(|id| id.is_nil()) {
            return Err(CommentsError::Validation(
                "parent_comment_id cannot be nil".to_string(),
            ));
        }
        let author_id = self.enforce_create_scope(&security)?;
        let body = serialize_comment_body(input.body)?;

        let thread =
            comment_thread::find_or_create_in_tx(txn, storage, &input.target_type, input.target_id)
                .await?;
        self.ensure_thread_is_open(&thread)?;
        let status = self.resolve_create_status(&security, input.status)?;

        if let Some(parent_comment_id) = input.parent_comment_id {
            let parent = self
                .find_comment_in_tx(txn, storage, parent_comment_id, true)
                .await?;
            if parent.thread_id != thread.id {
                return Err(CommentsError::Validation(
                    "Parent comment belongs to another thread".to_string(),
                ));
            }
        }

        let now = Utc::now();
        let position = comment::next_position_on_locked_thread(txn, storage, thread.id).await?;
        let comment_id = Uuid::new_v4();
        let locale = normalize_locale(&input.locale)?;

        storage
            .insert_on::<comment::Entity>(
                txn,
                [comment::Model {
                    id: comment_id,
                    thread_id: thread.id,
                    author_id,
                    parent_comment_id: input.parent_comment_id,
                    status: status.into(),
                    position,
                    revision: 1,
                    created_at: now.into(),
                    updated_at: now.into(),
                    deleted_at: None,
                }],
            )
            .await?;

        comment_body::ActiveModel {
            id: Set(Uuid::new_v4()),
            comment_id: Set(comment_id),
            locale: Set(locale),
            body: Set(body),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(txn)
        .await?;

        comment_thread::refresh_counters_on_locked_thread(txn, storage, thread.id).await?;

        self.publish_comment_created_in_tx(
            txn,
            CommentEventContext {
                storage,
                actor_id: security.user_id,
                comment_id,
                target_type: thread.target_type,
                target_id: thread.target_id,
                author_id,
            },
        )
        .await?;
        Ok(comment_id)
    }

    #[instrument(skip(self, security))]
    pub async fn get_comment(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<CommentRecord> {
        record_entrypoint("get_comment");
        let started = Instant::now();
        let result = async {
            if comment_id.is_nil() {
                return Err(CommentsError::Validation(
                    "comment_id cannot be nil".to_string(),
                ));
            }
            self.enforce_read_scope(&security, Action::Read)?;
            let locale = normalize_locale(locale)?;
            let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

            let txn = crate::public_read::begin_comment_read_snapshot(&self.db).await?;
            let comment = self
                .find_comment_in_tx(&txn, storage, comment_id, false)
                .await?;
            // The canonical owner cannot determine whether an arbitrary
            // consumer target is publicly visible. Generic COMMENTS_READ
            // therefore authorizes only own comments, not another author's
            // unpublished/approved content. Consumer public reads must use
            // the approved-only port and apply their own target visibility.
            if !self.can_moderate(&security) && security.user_id != Some(comment.author_id) {
                return Err(CommentsError::CommentNotFound(comment_id));
            }
            let thread = comment_thread::Entity::find_by_id(comment.thread_id)
                .filter(storage.predicate::<comment_thread::Entity>())
                .one(&txn)
                .await?
                .ok_or_else(|| CommentsError::CommentThreadNotFound {
                    target_type: "unknown".to_string(),
                    target_id: Uuid::nil(),
                })?;
            let bodies = storage
                .children::<comment::Entity, comment_body::Entity>()
                .filter(comment_body::Column::CommentId.eq(comment.id))
                .all(&txn)
                .await?;

            txn.commit().await?;
            self.build_comment_record(comment, thread, bodies, &locale, fallback_locale.as_deref())
        }
        .await;
        record_operation_result("comments.get_comment", started, &result);
        result
    }

    #[instrument(skip(self, security, input))]
    pub async fn update_comment(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        input: UpdateCommentInput,
    ) -> CommentsResult<CommentRecord> {
        record_entrypoint("update_comment");
        let started = Instant::now();
        let result = async {
            let txn = self.db.begin().await?;
            let record = self
                .update_comment_in_tx(&txn, storage, security, comment_id, input)
                .await?;
            txn.commit().await?;
            Ok(record)
        }
        .await;
        record_operation_result("comments.update_comment", started, &result);
        result
    }

    #[instrument(skip(self, txn, security, input), fields(storage = ?storage, comment_id = %comment_id))]
    pub(crate) async fn update_comment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        input: UpdateCommentInput,
    ) -> CommentsResult<CommentRecord> {
        if comment_id.is_nil() {
            return Err(CommentsError::Validation(
                "comment_id cannot be nil".to_string(),
            ));
        }
        let locale = normalize_locale(&input.locale)?;
        let candidate = self
            .find_comment_in_tx(txn, storage, comment_id, false)
            .await?;
        self.enforce_owned_scope(&security, Action::Update, candidate.author_id)?;
        let (thread, existing) = self
            .lock_live_comment_in_tx(txn, storage, candidate)
            .await?;
        self.enforce_owned_scope(&security, Action::Update, existing.author_id)?;
        require_comment_revision(input.expected_revision, existing.revision)?;

        if let Some(body) = input.body {
            let body = serialize_comment_body(body)?;
            if self
                .upsert_body_in_tx(txn, storage, comment_id, &locale, body)
                .await?
            {
                let active = comment::ActiveModel {
                    revision: Set(next_comment_revision(existing.revision)?),
                    updated_at: Set(Utc::now().into()),
                    ..Default::default()
                };
                write_locked_comment(txn, storage, &existing, active).await?;

                self.publish_comment_updated_in_tx(
                    txn,
                    CommentEventContext {
                        storage,
                        actor_id: security.user_id,
                        comment_id,
                        target_type: thread.target_type,
                        target_id: thread.target_id,
                        author_id: existing.author_id,
                    },
                )
                .await?;
            }
        }

        self.get_comment_record_in_tx(txn, storage, comment_id, &locale, None)
            .await
    }

    #[instrument(skip(self, security))]
    pub async fn delete_comment(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        expected_revision: Option<i64>,
    ) -> CommentsResult<()> {
        record_entrypoint("delete_comment");
        let started = Instant::now();
        let result = async {
            let txn = self.db.begin().await?;
            self.delete_comment_record_in_tx(
                &txn,
                storage,
                security,
                comment_id,
                expected_revision,
            )
            .await?;
            txn.commit().await?;
            Ok(())
        }
        .await;
        record_operation_result("comments.delete_comment", started, &result);
        result
    }

    #[instrument(skip(self, txn, security), fields(storage = ?storage, comment_id = %comment_id))]
    pub async fn delete_comment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        expected_revision: Option<i64>,
    ) -> CommentsResult<()> {
        self.delete_comment_record_in_tx(txn, storage, security, comment_id, expected_revision)
            .await
            .map(|_| ())
    }

    #[instrument(skip(self, txn, security), fields(storage = ?storage, comment_id = %comment_id))]
    pub(crate) async fn delete_comment_record_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        expected_revision: Option<i64>,
    ) -> CommentsResult<DeletedCommentReceipt> {
        if comment_id.is_nil() {
            return Err(CommentsError::Validation(
                "comment_id cannot be nil".to_string(),
            ));
        }
        // Only a trusted system compensation may delete without a reviewed revision.
        if expected_revision.is_none() && security.actor_kind != SecurityActorKind::System {
            return Err(CommentsError::Validation(
                "Expected comment revision is required".into(),
            ));
        }
        let candidate = self
            .find_comment_in_tx(txn, storage, comment_id, false)
            .await?;
        self.enforce_owned_scope(&security, Action::Delete, candidate.author_id)?;
        let (thread, existing) = self
            .lock_live_comment_in_tx(txn, storage, candidate)
            .await?;
        self.enforce_owned_scope(&security, Action::Delete, existing.author_id)?;
        if let Some(expected) = expected_revision {
            require_comment_revision(expected, existing.revision)?;
        }

        let revision = next_comment_revision(existing.revision)?;
        let author_id = existing.author_id;
        let active = comment::ActiveModel {
            revision: Set(revision),
            deleted_at: Set(Some(Utc::now().into())),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        write_locked_comment(txn, storage, &existing, active).await?;
        comment_thread::refresh_counters_on_locked_thread(txn, storage, thread.id).await?;
        self.publish_comment_deleted_in_tx(
            txn,
            CommentEventContext {
                storage,
                actor_id: security.user_id,
                comment_id,
                target_type: thread.target_type.clone(),
                target_id: thread.target_id,
                author_id,
            },
        )
        .await?;
        Ok(DeletedCommentReceipt {
            comment_id,
            target_type: thread.target_type,
            target_id: thread.target_id,
            author_id,
        })
    }

    /// Compatibility proof for a legacy null deletion receipt. Never reads
    /// comment bodies or returns an identity for a still-live comment.
    pub(crate) async fn deleted_comment_identity(
        &self,
        storage: StorageScope,
        comment_id: Uuid,
    ) -> CommentsResult<Option<DeletedCommentReceipt>> {
        let Some((comment, Some(thread))) = comment::Entity::find_by_id(comment_id)
            .filter(storage.predicate::<comment::Entity>())
            .filter(comment::Column::DeletedAt.is_not_null())
            .find_also_related(comment_thread::Entity)
            .filter(storage.predicate::<comment_thread::Entity>())
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(DeletedCommentReceipt {
            comment_id,
            target_type: thread.target_type,
            target_id: thread.target_id,
            author_id: comment.author_id,
        }))
    }

    async fn publish_comment_created_in_tx(
        &self,
        txn: &DatabaseTransaction,
        event: CommentEventContext,
    ) -> CommentsResult<()> {
        let Some(event_bus) = &self.event_bus else {
            return Ok(());
        };

        event_bus
            .publish_bound_in_tx(
                txn,
                event.storage,
                event.actor_id,
                DomainEvent::CommentCreated {
                    comment_id: event.comment_id,
                    target_type: event.target_type,
                    target_id: event.target_id,
                    author_id: event.author_id,
                },
            )
            .await
            .map_err(|error| CommentsError::EventPublication(error.to_string()))
    }

    async fn publish_comment_updated_in_tx(
        &self,
        txn: &DatabaseTransaction,
        event: CommentEventContext,
    ) -> CommentsResult<()> {
        let Some(event_bus) = &self.event_bus else {
            return Ok(());
        };

        event_bus
            .publish_bound_in_tx(
                txn,
                event.storage,
                event.actor_id,
                DomainEvent::CommentUpdated {
                    comment_id: event.comment_id,
                    target_type: event.target_type,
                    target_id: event.target_id,
                    author_id: event.author_id,
                },
            )
            .await
            .map_err(|error| CommentsError::EventPublication(error.to_string()))
    }

    async fn publish_comment_status_changed_in_tx(
        &self,
        txn: &DatabaseTransaction,
        event: CommentEventContext,
        old_status: &str,
        new_status: &str,
    ) -> CommentsResult<()> {
        let Some(event_bus) = &self.event_bus else {
            return Ok(());
        };

        event_bus
            .publish_bound_in_tx(
                txn,
                event.storage,
                event.actor_id,
                DomainEvent::CommentStatusChanged {
                    comment_id: event.comment_id,
                    target_type: event.target_type,
                    target_id: event.target_id,
                    author_id: event.author_id,
                    old_status: old_status.to_string(),
                    new_status: new_status.to_string(),
                },
            )
            .await
            .map_err(|error| CommentsError::EventPublication(error.to_string()))
    }

    async fn publish_comment_deleted_in_tx(
        &self,
        txn: &DatabaseTransaction,
        event: CommentEventContext,
    ) -> CommentsResult<()> {
        let Some(event_bus) = &self.event_bus else {
            return Ok(());
        };

        event_bus
            .publish_bound_in_tx(
                txn,
                event.storage,
                event.actor_id,
                DomainEvent::CommentDeleted {
                    comment_id: event.comment_id,
                    target_type: event.target_type,
                    target_id: event.target_id,
                    author_id: event.author_id,
                },
            )
            .await
            .map_err(|error| CommentsError::EventPublication(error.to_string()))
    }

    #[instrument(skip(self, security))]
    pub async fn list_comments_for_target(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        target_type: &str,
        target_id: Uuid,
        filter: ListCommentsFilter,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<(Vec<CommentListItem>, u64)> {
        record_entrypoint("list_comments_for_target");
        let started = Instant::now();
        let result = async {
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
            // Full thread state contains pending/spam/trash entries, so a
            // generic read/list grant cannot authorize this owner projection.
            self.enforce_moderation_scope(&security)?;
            let locale = normalize_locale(&filter.locale)?;
            let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
            let requested_limit = Some(filter.per_page);
            let effective_limit = filter.per_page.max(1);
            let page_index = checked_page_index(filter.page, effective_limit)?;

            let txn = crate::public_read::begin_comment_read_snapshot(&self.db).await?;
            let thread_lookup_started = Instant::now();
            let thread = storage
                .rows::<comment_thread::Entity>()
                .filter(comment_thread::Column::TargetType.eq(target_type))
                .filter(comment_thread::Column::TargetId.eq(target_id))
                .one(&txn)
                .await?;
            metrics::record_read_path_query(
                LIBRARY_PATH,
                "comments.list_comments_for_target",
                "comment_threads.lookup",
                thread_lookup_started.elapsed().as_secs_f64(),
                if thread.is_some() { 1 } else { 0 },
            );

            let Some(thread) = thread else {
                metrics::record_read_path_budget(
                    LIBRARY_PATH,
                    "comments.list_comments_for_target",
                    requested_limit,
                    effective_limit,
                    0,
                );
                txn.commit().await?;
                return Ok((Vec::new(), 0));
            };

            let paginator = storage
                .rows::<comment::Entity>()
                .filter(comment::Column::ThreadId.eq(thread.id))
                .filter(comment::Column::DeletedAt.is_null())
                .order_by_asc(comment::Column::Position)
                .paginate(&txn, effective_limit);

            let page_query_started = Instant::now();
            let total = paginator.num_items().await?;
            let comments = paginator.fetch_page(page_index).await?;
            metrics::record_read_path_query(
                LIBRARY_PATH,
                "comments.list_comments_for_target",
                "comments.page",
                page_query_started.elapsed().as_secs_f64(),
                comments.len() as u64,
            );

            let comment_ids: Vec<Uuid> = comments.iter().map(|item| item.id).collect();
            let body_query_started = Instant::now();
            let bodies = storage
                .children::<comment::Entity, comment_body::Entity>()
                .filter(comment_body::Column::CommentId.is_in(comment_ids))
                .all(&txn)
                .await?;
            metrics::record_read_path_query(
                LIBRARY_PATH,
                "comments.list_comments_for_target",
                "comment_bodies.batch",
                body_query_started.elapsed().as_secs_f64(),
                bodies.len() as u64,
            );

            txn.commit().await?;
            let mut bodies_map: HashMap<Uuid, Vec<comment_body::Model>> = HashMap::new();
            for body in bodies {
                bodies_map.entry(body.comment_id).or_default().push(body);
            }

            let items = comments
                .into_iter()
                .map(|item| {
                    let resolved = resolve_body(
                        bodies_map.remove(&item.id).unwrap_or_default(),
                        &locale,
                        fallback_locale.as_deref(),
                    )?;
                    let projection = project_comment_body(&resolved.body)?;
                    let preview: String = projection.plain_text.chars().take(200).collect();

                    Ok(CommentListItem {
                        id: item.id,
                        revision: item.revision,
                        thread_id: item.thread_id,
                        target_type: thread.target_type.clone(),
                        target_id: thread.target_id,
                        requested_locale: locale.clone(),
                        effective_locale: resolved.effective_locale,
                        author_id: item.author_id,
                        parent_comment_id: item.parent_comment_id,
                        body_preview: preview,
                        status: item.status.into(),
                        position: item.position,
                        created_at: item.created_at.to_rfc3339(),
                    })
                })
                .collect::<CommentsResult<Vec<_>>>()?;

            metrics::record_read_path_budget(
                LIBRARY_PATH,
                "comments.list_comments_for_target",
                requested_limit,
                effective_limit,
                items.len(),
            );

            Ok((items, total))
        }
        .await;
        record_operation_result("comments.list_comments_for_target", started, &result);
        result
    }

    #[instrument(skip(self, security), fields(storage = ?storage, target_type = %target_type, target_id = %target_id, status = ?status))]
    pub async fn set_thread_status_for_target(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        target_type: &str,
        target_id: Uuid,
        status: crate::dto::CommentThreadStatus,
        expected_revision: i64,
    ) -> CommentsResult<()> {
        record_entrypoint("set_thread_status_for_target");
        let started = Instant::now();
        let result = async {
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
            self.enforce_moderation_scope(&security)?;
            let txn = self.db.begin().await?;
            // Acquire the writer fence before reading status, including a no-op.
            // SELECT FOR UPDATE alone does not serialize writers on SQLite.
            let fence = comment_thread::Entity::update_many()
                .col_expr(
                    comment_thread::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::col(comment_thread::Column::UpdatedAt),
                )
                .filter(storage.predicate::<comment_thread::Entity>())
                .filter(comment_thread::Column::TargetType.eq(target_type))
                .filter(comment_thread::Column::TargetId.eq(target_id))
                .exec(&txn)
                .await?;
            let missing = || CommentsError::CommentThreadNotFound {
                target_type: target_type.to_string(),
                target_id,
            };
            if fence.rows_affected != 1 {
                return Err(missing());
            }
            let thread = storage
                .rows::<comment_thread::Entity>()
                .filter(comment_thread::Column::TargetType.eq(target_type))
                .filter(comment_thread::Column::TargetId.eq(target_id))
                .lock_exclusive()
                .one(&txn)
                .await?
                .ok_or_else(missing)?;
            Self::apply_locked_thread_status(&txn, storage, thread, status, expected_revision)
                .await?;
            txn.commit().await?;
            Ok(())
        }
        .await;
        record_operation_result("comments.set_thread_status_for_target", started, &result);
        result
    }

    #[instrument(skip(self, security))]
    pub async fn list_threads(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: crate::dto::ListThreadsFilter,
    ) -> CommentsResult<(Vec<CommentThreadSummary>, u64)> {
        record_entrypoint("list_threads");
        let started = Instant::now();
        let result = async {
            // Full thread state contains pending/spam/trash entries, so a
            // generic read/list grant cannot authorize this owner projection.
            self.enforce_moderation_scope(&security)?;

            let per_page = filter.per_page.max(1);
            let page_index = checked_page_index(filter.page, per_page)?;
            let mut query = storage
                .rows::<comment_thread::Entity>()
                .order_by_desc(comment_thread::Column::LastCommentedAt)
                .order_by_desc(comment_thread::Column::UpdatedAt)
                .order_by_asc(comment_thread::Column::Id);

            if let Some(target_type) = filter
                .target_type
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                query = query.filter(comment_thread::Column::TargetType.eq(target_type));
            }

            if let Some(thread_status) = filter.thread_status {
                query = query.filter(comment_thread::Column::Status.eq(
                    crate::entities::status::StoredCommentThreadStatus::from(thread_status),
                ));
            }

            if let Some(comment_status) = filter.comment_status {
                query = query
                    .join(
                        JoinType::InnerJoin,
                        comment_thread::Relation::Comments.def(),
                    )
                    .filter(storage.predicate::<comment::Entity>())
                    .filter(comment::Column::DeletedAt.is_null())
                    .filter(comment::Column::Status.eq(
                        crate::entities::status::StoredCommentStatus::from(comment_status),
                    ))
                    .distinct();
            }

            let txn = crate::public_read::begin_comment_read_snapshot(&self.db).await?;
            let paginator = query.paginate(&txn, per_page);
            let total = paginator.num_items().await?;
            let threads = paginator.fetch_page(page_index).await?;
            txn.commit().await?;

            Ok((
                threads
                    .into_iter()
                    .map(|thread| Self::map_thread_summary(storage, thread))
                    .collect::<Vec<_>>(),
                total,
            ))
        }
        .await;
        record_operation_result("comments.list_threads", started, &result);
        result
    }

    #[instrument(skip(self, security))]
    pub async fn get_thread_detail(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        filter: crate::dto::GetThreadDetailFilter,
    ) -> CommentsResult<CommentThreadDetail> {
        record_entrypoint("get_thread_detail");
        let started = Instant::now();
        let result = async {
            if filter.thread_id.is_nil() {
                return Err(CommentsError::Validation(
                    "thread_id cannot be nil".to_string(),
                ));
            }
            // Full thread state contains pending/spam/trash entries, so a
            // generic read/list grant cannot authorize this owner projection.
            self.enforce_moderation_scope(&security)?;
            let locale = normalize_locale(&filter.locale)?;
            let fallback_locale = filter
                .fallback_locale
                .as_deref()
                .map(normalize_locale)
                .transpose()?;
            let per_page = filter.per_page.max(1);
            let page_index = checked_page_index(filter.page, per_page)?;
            let txn = crate::public_read::begin_comment_read_snapshot(&self.db).await?;
            let thread = comment_thread::Entity::find_by_id(filter.thread_id)
                .filter(storage.predicate::<comment_thread::Entity>())
                .one(&txn)
                .await?
                .ok_or_else(|| CommentsError::CommentThreadNotFound {
                    target_type: "unknown".to_string(),
                    target_id: Uuid::nil(),
                })?;

            let paginator = storage
                .rows::<comment::Entity>()
                .filter(comment::Column::ThreadId.eq(thread.id))
                .filter(comment::Column::DeletedAt.is_null())
                .order_by_asc(comment::Column::Position)
                .paginate(&txn, per_page);
            let total_comments = paginator.num_items().await?;
            let comments = paginator.fetch_page(page_index).await?;

            let comment_ids = comments.iter().map(|item| item.id).collect::<Vec<_>>();
            let mut bodies_map: HashMap<Uuid, Vec<comment_body::Model>> = HashMap::new();
            if !comment_ids.is_empty() {
                let bodies = storage
                    .children::<comment::Entity, comment_body::Entity>()
                    .filter(comment_body::Column::CommentId.is_in(comment_ids))
                    .all(&txn)
                    .await?;
                for body in bodies {
                    bodies_map.entry(body.comment_id).or_default().push(body);
                }
            }

            txn.commit().await?;
            let comments = comments
                .into_iter()
                .map(|comment| {
                    let comment_id = comment.id;
                    self.build_comment_record(
                        comment,
                        thread.clone(),
                        bodies_map.remove(&comment_id).unwrap_or_default(),
                        &locale,
                        fallback_locale.as_deref(),
                    )
                })
                .collect::<CommentsResult<Vec<_>>>()?;

            Ok(CommentThreadDetail {
                thread: Self::map_thread_summary(storage, thread),
                comments,
                total_comments,
            })
        }
        .await;
        record_operation_result("comments.get_thread_detail", started, &result);
        result
    }

    #[instrument(skip(self, security), fields(storage = ?storage, comment_id = %comment_id, status = ?status))]
    pub async fn set_comment_status(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        status: crate::dto::CommentStatus,
        expected_revision: i64,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<CommentRecord> {
        record_entrypoint("set_comment_status");
        let started = Instant::now();
        let result = async {
            let txn = self.db.begin().await?;
            let record = self
                .set_comment_status_in_tx(
                    &txn,
                    storage,
                    security,
                    comment_id,
                    status,
                    expected_revision,
                    locale,
                    fallback_locale,
                )
                .await?;
            txn.commit().await?;
            Ok(record)
        }
        .await;
        record_operation_result("comments.set_comment_status", started, &result);
        result
    }

    #[instrument(skip(self, txn, security), fields(storage = ?storage, comment_id = %comment_id, status = ?status))]
    pub(crate) async fn set_comment_status_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        comment_id: Uuid,
        status: crate::dto::CommentStatus,
        expected_revision: i64,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<CommentRecord> {
        if comment_id.is_nil() {
            return Err(CommentsError::Validation(
                "comment_id cannot be nil".to_string(),
            ));
        }
        self.enforce_moderation_scope(&security)?;
        if expected_revision <= 0 {
            return Err(CommentsError::Validation(
                "Expected comment revision must be positive".into(),
            ));
        }
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;

        let candidate = self
            .find_comment_in_tx(txn, storage, comment_id, false)
            .await?;
        let (thread, existing) = self
            .lock_live_comment_in_tx(txn, storage, candidate)
            .await?;
        require_comment_revision(expected_revision, existing.revision)?;
        if existing.status != status.into() {
            let old_status = comment_status_wire(existing.status.into());
            let new_status = comment_status_wire(status);

            let active = comment::ActiveModel {
                revision: Set(next_comment_revision(existing.revision)?),
                status: Set(status.into()),
                updated_at: Set(Utc::now().into()),
                ..Default::default()
            };
            write_locked_comment(txn, storage, &existing, active).await?;

            self.publish_comment_status_changed_in_tx(
                txn,
                CommentEventContext {
                    storage,
                    actor_id: security.user_id,
                    comment_id,
                    target_type: thread.target_type,
                    target_id: thread.target_id,
                    author_id: existing.author_id,
                },
                old_status,
                new_status,
            )
            .await?;
        }

        self.get_comment_record_in_tx(
            txn,
            storage,
            comment_id,
            &locale,
            fallback_locale.as_deref(),
        )
        .await
    }

    #[instrument(skip(self, security), fields(storage = ?storage, thread_id = %thread_id, status = ?status))]
    pub async fn set_thread_status(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        thread_id: Uuid,
        status: crate::dto::CommentThreadStatus,
        expected_revision: i64,
    ) -> CommentsResult<CommentThreadSummary> {
        record_entrypoint("set_thread_status");
        let started = Instant::now();
        let result = async {
            let txn = self.db.begin().await?;
            let thread = self
                .set_thread_status_in_tx(
                    &txn,
                    storage,
                    security,
                    thread_id,
                    status,
                    expected_revision,
                )
                .await?;
            txn.commit().await?;
            Ok(thread)
        }
        .await;
        record_operation_result("comments.set_thread_status", started, &result);
        result
    }

    /// The caller owns the transaction and must fence the command receipt first.
    pub(crate) async fn set_thread_status_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        security: SecurityContext,
        thread_id: Uuid,
        status: crate::dto::CommentThreadStatus,
        expected_revision: i64,
    ) -> CommentsResult<CommentThreadSummary> {
        if thread_id.is_nil() {
            return Err(CommentsError::Validation(
                "thread_id cannot be nil".to_string(),
            ));
        }
        self.enforce_moderation_scope(&security)?;
        let fence = comment_thread::Entity::update_many()
            .col_expr(
                comment_thread::Column::UpdatedAt,
                sea_orm::sea_query::Expr::col(comment_thread::Column::UpdatedAt),
            )
            .filter(storage.predicate::<comment_thread::Entity>())
            .filter(comment_thread::Column::Id.eq(thread_id))
            .exec(txn)
            .await?;
        let missing = || CommentsError::CommentThreadNotFound {
            target_type: "unknown".to_string(),
            target_id: Uuid::nil(),
        };
        if fence.rows_affected != 1 {
            return Err(missing());
        }
        let thread = comment_thread::Entity::find_by_id(thread_id)
            .filter(storage.predicate::<comment_thread::Entity>())
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or_else(missing)?;
        let thread =
            Self::apply_locked_thread_status(txn, storage, thread, status, expected_revision)
                .await?;
        Ok(Self::map_thread_summary(storage, thread))
    }

    /// Caller must hold the tenant-qualified thread writer fence in this transaction.
    async fn apply_locked_thread_status(
        txn: &DatabaseTransaction,
        storage: StorageScope,
        thread: comment_thread::Model,
        status: crate::dto::CommentThreadStatus,
        expected_revision: i64,
    ) -> CommentsResult<comment_thread::Model> {
        if expected_revision <= 0 {
            return Err(CommentsError::Validation(
                "Expected thread status revision must be positive".into(),
            ));
        }
        if thread.status_revision <= 0 {
            return Err(
                sea_orm::DbErr::Custom("Invalid stored thread status revision".into()).into(),
            );
        }
        if expected_revision != thread.status_revision {
            return Err(CommentsError::StaleRevision {
                expected: expected_revision,
                actual: thread.status_revision,
            });
        }
        if thread.status == status.into() {
            return Ok(thread);
        }

        let revision = thread
            .status_revision
            .checked_add(1)
            .ok_or_else(|| sea_orm::DbErr::Custom("Thread status revision exhausted".into()))?;
        let updated = comment_thread::Entity::update_many()
            .set(comment_thread::ActiveModel {
                status: Set(status.into()),
                status_revision: Set(revision),
                updated_at: Set(Utc::now().into()),
                ..Default::default()
            })
            .filter(storage.predicate::<comment_thread::Entity>())
            .filter(comment_thread::Column::Id.eq(thread.id))
            .filter(comment_thread::Column::StatusRevision.eq(expected_revision))
            .exec(txn)
            .await?;
        check_one_write(
            updated.rows_affected,
            "Comment thread status write lost its locked row",
        )?;
        comment_thread::Entity::find_by_id(thread.id)
            .filter(storage.predicate::<comment_thread::Entity>())
            .one(txn)
            .await?
            .ok_or_else(|| {
                sea_orm::DbErr::Custom("Updated comment thread could not be read".into()).into()
            })
    }

    async fn get_comment_record_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        comment_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<CommentRecord> {
        let comment = self
            .find_comment_in_tx(txn, storage, comment_id, false)
            .await?;
        let thread = comment_thread::Entity::find_by_id(comment.thread_id)
            .filter(storage.predicate::<comment_thread::Entity>())
            .one(txn)
            .await?
            .ok_or_else(|| CommentsError::CommentThreadNotFound {
                target_type: "unknown".to_string(),
                target_id: Uuid::nil(),
            })?;
        let bodies = storage
            .children::<comment::Entity, comment_body::Entity>()
            .filter(comment_body::Column::CommentId.eq(comment.id))
            .all(txn)
            .await?;
        self.build_comment_record(comment, thread, bodies, locale, fallback_locale)
    }

    async fn find_comment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        comment_id: Uuid,
        include_deleted: bool,
    ) -> CommentsResult<comment::Model> {
        self.find_comment_inner(txn, storage, comment_id, include_deleted)
            .await
    }

    async fn find_comment_inner(
        &self,
        conn: &impl sea_orm::ConnectionTrait,
        storage: StorageScope,
        comment_id: Uuid,
        include_deleted: bool,
    ) -> CommentsResult<comment::Model> {
        if comment_id.is_nil() {
            return Err(CommentsError::Validation(
                "comment_id cannot be nil".to_string(),
            ));
        }
        let mut query =
            comment::Entity::find_by_id(comment_id).filter(storage.predicate::<comment::Entity>());
        if !include_deleted {
            query = query.filter(comment::Column::DeletedAt.is_null());
        }
        query
            .one(conn)
            .await?
            .ok_or(CommentsError::CommentNotFound(comment_id))
    }

    /// Thread-before-comment lock order for every mutation. The SQL no-op
    /// obtains a real SQLite writer fence, not merely SELECT FOR UPDATE.
    async fn lock_live_comment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        candidate: comment::Model,
    ) -> CommentsResult<(comment_thread::Model, comment::Model)> {
        let comment_id = candidate.id;
        let fence = comment_thread::Entity::update_many()
            .col_expr(
                comment_thread::Column::UpdatedAt,
                sea_orm::sea_query::Expr::col(comment_thread::Column::UpdatedAt),
            )
            .filter(storage.predicate::<comment_thread::Entity>())
            .filter(comment_thread::Column::Id.eq(candidate.thread_id))
            .exec(txn)
            .await?;
        if fence.rows_affected != 1 {
            return Err(CommentsError::CommentNotFound(comment_id));
        }
        let thread = comment_thread::Entity::find_by_id(candidate.thread_id)
            .filter(storage.predicate::<comment_thread::Entity>())
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or(CommentsError::CommentNotFound(comment_id))?;
        let existing = comment::Entity::find_by_id(comment_id)
            .filter(storage.predicate::<comment::Entity>())
            .filter(comment::Column::ThreadId.eq(thread.id))
            .filter(comment::Column::DeletedAt.is_null())
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or(CommentsError::CommentNotFound(comment_id))?;
        Ok((thread, existing))
    }

    async fn upsert_body_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: StorageScope,
        comment_id: Uuid,
        locale: &str,
        body: String,
    ) -> CommentsResult<bool> {
        let existing = storage
            .children::<comment::Entity, comment_body::Entity>()
            .filter(comment_body::Column::CommentId.eq(comment_id))
            .filter(comment_body::Column::Locale.eq(locale))
            .one(txn)
            .await?;

        match existing {
            Some(existing) if existing.body == body => return Ok(false),
            Some(existing) => {
                let mut active: comment_body::ActiveModel = existing.into();
                active.body = Set(body);
                active.updated_at = Set(Utc::now().into());
                active.update(txn).await?;
            }
            None => {
                comment_body::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    comment_id: Set(comment_id),
                    locale: Set(locale.to_string()),
                    body: Set(body),
                    created_at: Set(Utc::now().into()),
                    updated_at: Set(Utc::now().into()),
                }
                .insert(txn)
                .await?;
            }
        }

        Ok(true)
    }

    fn build_comment_record(
        &self,
        comment: comment::Model,
        thread: comment_thread::Model,
        bodies: Vec<comment_body::Model>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommentsResult<CommentRecord> {
        let resolved = resolve_body(bodies, locale, fallback_locale)?;
        let projection = project_comment_body(&resolved.body)?;
        Ok(CommentRecord {
            id: comment.id,
            revision: Some(comment.revision),
            thread_id: comment.thread_id,
            target_type: thread.target_type,
            target_id: thread.target_id,
            requested_locale: locale.to_string(),
            effective_locale: resolved.effective_locale,
            author_id: comment.author_id,
            parent_comment_id: comment.parent_comment_id,
            body: projection.view,
            body_text: projection.plain_text,
            status: comment.status.into(),
            position: comment.position,
            created_at: comment.created_at.to_rfc3339(),
            updated_at: comment.updated_at.to_rfc3339(),
        })
    }

    fn map_thread_summary(
        storage: StorageScope,
        thread: comment_thread::Model,
    ) -> CommentThreadSummary {
        CommentThreadSummary {
            id: thread.id,
            tenant_id: storage.for_adapter(),
            target_type: thread.target_type,
            target_id: thread.target_id,
            status: thread.status.into(),
            status_revision: thread.status_revision,
            comment_count: thread.comment_count,
            last_commented_at: thread.last_commented_at.map(|value| value.to_rfc3339()),
            created_at: thread.created_at.to_rfc3339(),
            updated_at: thread.updated_at.to_rfc3339(),
        }
    }

    fn enforce_create_scope(&self, security: &SecurityContext) -> CommentsResult<Uuid> {
        match security.get_scope(Resource::Comments, Action::Create) {
            PermissionScope::All | PermissionScope::Own => security
                .user_id
                .ok_or_else(|| CommentsError::Forbidden("Comment author is required".to_string())),
            PermissionScope::None => Err(CommentsError::Forbidden("Permission denied".to_string())),
        }
    }

    fn enforce_read_scope(&self, security: &SecurityContext, action: Action) -> CommentsResult<()> {
        if matches!(
            security.get_scope(Resource::Comments, action),
            PermissionScope::None
        ) {
            return Err(CommentsError::Forbidden("Permission denied".to_string()));
        }
        Ok(())
    }

    pub(crate) fn enforce_owned_scope(
        &self,
        security: &SecurityContext,
        action: Action,
        author_id: Uuid,
    ) -> CommentsResult<()> {
        match security.get_scope(Resource::Comments, action) {
            PermissionScope::All => Ok(()),
            PermissionScope::Own if security.user_id == Some(author_id) => Ok(()),
            PermissionScope::Own | PermissionScope::None => {
                Err(CommentsError::Forbidden("Permission denied".to_string()))
            }
        }
    }

    pub(crate) fn enforce_moderation_scope(
        &self,
        security: &SecurityContext,
    ) -> CommentsResult<()> {
        if self.can_moderate(security) {
            return Ok(());
        }
        Err(CommentsError::Forbidden("Permission denied".to_string()))
    }

    fn ensure_thread_is_open(&self, thread: &comment_thread::Model) -> CommentsResult<()> {
        if thread.status == crate::dto::CommentThreadStatus::Closed.into() {
            return Err(CommentsError::CommentThreadClosed {
                target_type: thread.target_type.clone(),
                target_id: thread.target_id,
            });
        }
        Ok(())
    }

    fn resolve_create_status(
        &self,
        security: &SecurityContext,
        requested: crate::dto::CommentStatus,
    ) -> CommentsResult<crate::dto::CommentStatus> {
        match requested {
            crate::dto::CommentStatus::Pending => Ok(requested),
            crate::dto::CommentStatus::Approved
            | crate::dto::CommentStatus::Spam
            | crate::dto::CommentStatus::Trash
                if self.can_moderate(security) =>
            {
                Ok(requested)
            }
            crate::dto::CommentStatus::Approved
            | crate::dto::CommentStatus::Spam
            | crate::dto::CommentStatus::Trash => Err(CommentsError::Forbidden(
                "Only moderators may bypass pending comment moderation".to_string(),
            )),
        }
    }

    fn can_moderate(&self, security: &SecurityContext) -> bool {
        !matches!(
            security.get_scope(Resource::Comments, Action::Moderate),
            PermissionScope::None
        ) || !matches!(
            security.get_scope(Resource::Comments, Action::Manage),
            PermissionScope::None
        )
    }
}

#[cfg(test)]
mod richtext_validation_tests {
    use super::*;
    use crate::migrations;
    use rustok_core::UserRole;
    use sea_orm_migration::SchemaManager;

    #[test]
    fn rejects_nodes_outside_the_comment_profile() {
        let document = serde_json::from_value(serde_json::json!({
            "type": "doc",
            "content": [{
                "type": "heading",
                "attrs": {"level": 2},
                "content": [{"type": "text", "text": "Not allowed"}]
            }]
        }))
        .expect("structural richtext should deserialize");
        let err =
            serialize_comment_body(document).expect_err("comment profile must reject headings");

        match err {
            CommentsError::Validation(message) => {
                assert!(message.contains("unsupported richtext node"))
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn rejects_an_empty_richtext_document() {
        let error = serialize_comment_body(rustok_api::RichTextDocument::empty())
            .expect_err("empty comments must fail validation");
        assert!(matches!(error, CommentsError::Validation(_)));
    }

    async fn setup_comments_service() -> CommentsService {
        let db_url = format!(
            "sqlite:file:comments_status_contract_{}?mode=memory&cache=shared",
            Uuid::new_v4()
        );
        let db = Database::connect(db_url)
            .await
            .expect("sqlite connection should succeed");
        let manager = SchemaManager::new(&db);
        for migration in migrations::migrations() {
            migration
                .up(&manager)
                .await
                .expect("comments migration should apply");
        }
        CommentsService::new(db)
    }

    #[tokio::test]
    async fn lifecycle_publication_uses_selected_events_writer_without_outbox_table() {
        use crate::dto::CommentStatus;
        use rustok_core::events::{EventEnvelope, EventTransport, ReliabilityLevel};
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use std::{any::Any, sync::Arc};

        // Contract double, not a real broker: persist the selected writer's
        // evidence in the owner transaction without any Outbox schema.
        struct SelectedWriter;

        #[async_trait::async_trait]
        impl EventTransport for SelectedWriter {
            async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
                Err(rustok_core::Error::Internal(
                    "non-transactional publication is forbidden in this fixture".into(),
                ))
            }

            fn supports_transactional_writes(&self) -> bool {
                true
            }

            async fn write_root_in_transaction(
                &self,
                txn: &DatabaseTransaction,
                envelope: EventEnvelope,
            ) -> rustok_core::Result<()> {
                txn.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO selected_writer_evidence (event_type) VALUES (?)",
                    vec![envelope.event.event_type().to_string().into()],
                ))
                .await?;
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::Streaming
            }

            fn as_any(&self) -> &dyn Any {
                self
            }
        }

        let fixture = setup_comments_service().await;
        let db = fixture.db;
        db.execute_unprepared("CREATE TABLE selected_writer_evidence (event_type TEXT NOT NULL)")
            .await
            .expect("writer fixture");
        let service = CommentsService::with_event_bus(
            db.clone(),
            TransactionalEventBus::new(Arc::new(SelectedWriter)),
        );
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let created = service
            .create_comment(
                storage,
                author.clone(),
                CreateCommentInput {
                    target_type: "blog_post".into(),
                    target_id: Uuid::new_v4(),
                    locale: "en".into(),
                    body: test_document("selected writer fixture"),
                    parent_comment_id: None,
                    status: CommentStatus::Pending,
                },
            )
            .await
            .expect("create through selected writer");
        db.execute_unprepared(
            "CREATE TRIGGER reject_selected_writer BEFORE INSERT ON selected_writer_evidence
             WHEN NEW.event_type = 'comment.status_changed'
             BEGIN SELECT RAISE(ABORT, 'selected writer rejected'); END;",
        )
        .await
        .expect("install writer failure");
        assert!(
            service
                .set_comment_status(
                    storage,
                    author.clone(),
                    created.id,
                    CommentStatus::Approved,
                    1,
                    "en",
                    None,
                )
                .await
                .is_err()
        );
        let stored = comment::Entity::find_by_id(created.id)
            .one(&db)
            .await
            .expect("read after rollback")
            .expect("comment exists");
        assert_eq!(
            crate::dto::CommentStatus::from(stored.status),
            CommentStatus::Pending
        );
        assert_eq!(stored.revision, 1);
        db.execute_unprepared("DROP TRIGGER reject_selected_writer")
            .await
            .expect("remove writer failure");
        service
            .set_comment_status(
                storage,
                author.clone(),
                created.id,
                CommentStatus::Approved,
                1,
                "en",
                None,
            )
            .await
            .expect("retry through selected writer");
        service
            .update_comment(
                storage,
                author.clone(),
                created.id,
                UpdateCommentInput {
                    expected_revision: 2,
                    locale: "en".into(),
                    body: Some(test_document("changed")),
                },
            )
            .await
            .expect("body mutation through selected writer");
        service
            .delete_comment(storage, author, created.id, Some(3))
            .await
            .expect("delete through selected writer");

        let rows = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT event_type FROM selected_writer_evidence ORDER BY rowid".to_string(),
            ))
            .await
            .expect("writer evidence");
        let types: Vec<String> = rows
            .iter()
            .map(|row| row.try_get("", "event_type").expect("event type"))
            .collect();
        assert_eq!(
            types,
            vec![
                "comment.created".to_string(),
                "comment.status_changed".to_string(),
                "comment.updated".to_string(),
                "comment.deleted".to_string(),
            ]
        );
        let outbox = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sys_events'"
                    .to_string(),
            ))
            .await
            .expect("schema inspection");
        assert!(
            outbox.is_none(),
            "the selected writer must not require Outbox"
        );
    }

    #[tokio::test]
    async fn transactional_lifecycle_commands_publish_and_moderation_rolls_back() {
        use crate::dto::CommentStatus;
        use rustok_outbox::{OutboxTransport, SysEventsMigration};
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use sea_orm_migration::MigrationTrait;
        use std::sync::Arc;

        let fixture = setup_comments_service().await;
        let db = fixture.db;
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("outbox migration");
        let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let service = CommentsService::with_event_bus(db.clone(), bus);
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let target_id = Uuid::new_v4();

        async fn count(db: &DatabaseConnection, event_type: &str) -> i64 {
            db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = ?",
                vec![event_type.to_string().into()],
            ))
            .await
            .expect("outbox read")
            .expect("outbox count")
            .try_get("", "count")
            .expect("count")
        }

        // Even callers of the lower-level transaction commands must publish
        // the lifecycle fact once when a host writer is configured.
        let txn = db.begin().await.expect("begin create");
        let comment_id = service
            .create_comment_in_tx(
                &txn,
                storage,
                author.clone(),
                CreateCommentInput {
                    target_type: "blog_post".into(),
                    target_id,
                    locale: "en".into(),
                    body: test_document("moderation fixture"),
                    parent_comment_id: None,
                    status: CommentStatus::Pending,
                },
            )
            .await
            .expect("create");
        txn.commit().await.expect("commit create");
        assert_eq!(count(&db, "comment.created").await, 1);

        db.execute_unprepared(
            "CREATE TRIGGER reject_comment_moderation BEFORE INSERT ON sys_events
             WHEN NEW.event_type = 'comment.status_changed'
             BEGIN SELECT RAISE(ABORT, 'moderation outbox rejected'); END;",
        )
        .await
        .expect("install failure");
        assert!(
            service
                .set_comment_status(
                    storage,
                    author.clone(),
                    comment_id,
                    CommentStatus::Approved,
                    1,
                    "en",
                    None,
                )
                .await
                .is_err()
        );
        let row = comment::Entity::find_by_id(comment_id)
            .one(&db)
            .await
            .expect("comment read")
            .expect("comment exists");
        assert_eq!(
            crate::dto::CommentStatus::from(row.status),
            CommentStatus::Pending
        );
        assert_eq!(row.revision, 1);
        assert_eq!(count(&db, "comment.status_changed").await, 0);

        db.execute_unprepared("DROP TRIGGER reject_comment_moderation")
            .await
            .expect("remove failure");
        for expected_revision in 1..=2 {
            service
                .set_comment_status(
                    storage,
                    author.clone(),
                    comment_id,
                    CommentStatus::Approved,
                    expected_revision,
                    "en",
                    None,
                )
                .await
                .expect("moderation");
        }
        assert_eq!(count(&db, "comment.status_changed").await, 1);
        let row = comment::Entity::find_by_id(comment_id)
            .one(&db)
            .await
            .expect("comment read")
            .expect("comment exists");
        assert_eq!(row.revision, 2);

        let txn = db.begin().await.expect("begin delete");
        service
            .delete_comment_in_tx(&txn, storage, author, comment_id, Some(2))
            .await
            .expect("delete");
        txn.commit().await.expect("commit delete");
        assert_eq!(count(&db, "comment.deleted").await, 1);
        let row = comment::Entity::find_by_id(comment_id)
            .one(&db)
            .await
            .expect("comment read")
            .expect("comment exists");
        assert_eq!(row.revision, 3);
        assert!(row.deleted_at.is_some());
    }

    #[tokio::test]
    async fn comment_revision_advances_only_on_real_mutations() {
        use crate::dto::CommentStatus;

        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let created = service
            .create_comment(
                storage,
                author.clone(),
                CreateCommentInput {
                    target_type: "blog_post".into(),
                    target_id: Uuid::new_v4(),
                    locale: "en".into(),
                    body: test_document("first"),
                    parent_comment_id: None,
                    status: CommentStatus::Pending,
                },
            )
            .await
            .expect("create comment");
        let load = || async {
            comment::Entity::find_by_id(created.id)
                .one(&service.db)
                .await
                .expect("read comment")
                .expect("comment exists")
        };
        assert_eq!(load().await.revision, 1);

        service
            .update_comment(
                storage,
                author.clone(),
                created.id,
                UpdateCommentInput {
                    expected_revision: 1,
                    locale: "en".into(),
                    body: Some(test_document("first")),
                },
            )
            .await
            .expect("identical body");
        service
            .set_comment_status(
                storage,
                author.clone(),
                created.id,
                CommentStatus::Pending,
                1,
                "en",
                None,
            )
            .await
            .expect("identical status");
        assert_eq!(load().await.revision, 1);

        service
            .set_comment_status(
                storage,
                author.clone(),
                created.id,
                CommentStatus::Approved,
                1,
                "en",
                None,
            )
            .await
            .expect("approve");
        assert_eq!(load().await.revision, 2);

        service
            .update_comment(
                storage,
                author.clone(),
                created.id,
                UpdateCommentInput {
                    expected_revision: 2,
                    locale: "en".into(),
                    body: Some(test_document("second")),
                },
            )
            .await
            .expect("edit body");
        assert_eq!(load().await.revision, 3);

        for body in [Some(test_document("stale body")), None] {
            let error = service
                .update_comment(
                    storage,
                    author.clone(),
                    created.id,
                    UpdateCommentInput {
                        expected_revision: 2,
                        locale: "en".into(),
                        body,
                    },
                )
                .await
                .expect_err("stale update must fail, including a no-op");
            assert!(matches!(
                error,
                CommentsError::StaleRevision {
                    expected: 2,
                    actual: 3
                }
            ));
        }
        assert!(matches!(
            service
                .delete_comment(storage, author.clone(), created.id, Some(2))
                .await,
            Err(CommentsError::StaleRevision {
                expected: 2,
                actual: 3
            })
        ));
        assert!(matches!(
            service
                .delete_comment(storage, author.clone(), created.id, None)
                .await,
            Err(CommentsError::Validation(_))
        ));
        assert_eq!(load().await.revision, 3);
        let current = service
            .get_comment(storage, author.clone(), created.id, "en", None)
            .await
            .unwrap();
        assert_eq!(current.body_text, "second");
        assert_eq!(current.revision, Some(3));

        service
            .delete_comment(storage, author, created.id, Some(3))
            .await
            .expect("soft delete");
        let deleted = load().await;
        assert_eq!(deleted.revision, 4);
        assert!(deleted.deleted_at.is_some());
    }

    #[tokio::test]
    async fn exhausted_comment_revision_rolls_back_body_mutation() {
        use crate::dto::CommentStatus;

        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let author = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let created = service
            .create_comment(
                storage,
                author.clone(),
                CreateCommentInput {
                    target_type: "blog_post".into(),
                    target_id: Uuid::new_v4(),
                    locale: "en".into(),
                    body: test_document("before"),
                    parent_comment_id: None,
                    status: CommentStatus::Pending,
                },
            )
            .await
            .expect("create comment");
        comment::Entity::update_many()
            .col_expr(
                comment::Column::Revision,
                sea_orm::sea_query::Expr::value(i64::MAX),
            )
            .filter(comment::Column::Id.eq(created.id))
            .filter(storage.predicate::<comment::Entity>())
            .exec(&service.db)
            .await
            .expect("exhausted revision fixture");
        assert!(
            service
                .update_comment(
                    storage,
                    author.clone(),
                    created.id,
                    UpdateCommentInput {
                        expected_revision: i64::MAX,
                        locale: "en".into(),
                        body: Some(test_document("after"))
                    },
                )
                .await
                .is_err()
        );
        let current = service
            .get_comment(storage, author, created.id, "en", None)
            .await
            .expect("read after failed mutation");
        assert_eq!(current.body_text, created.body_text);
        let row = comment::Entity::find_by_id(created.id)
            .one(&service.db)
            .await
            .expect("read revision")
            .expect("comment exists");
        assert_eq!(row.revision, i64::MAX);
    }

    #[test]
    fn comment_revision_rejects_invalid_or_exhausted_predecessors() {
        assert_eq!(next_comment_revision(1).expect("next revision"), 2);
        assert!(next_comment_revision(0).is_err());
        assert!(next_comment_revision(-1).is_err());
        assert!(next_comment_revision(i64::MAX).is_err());
    }

    #[tokio::test]
    async fn closed_thread_rejects_new_comment_creation() {
        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let target_id = Uuid::new_v4();
        let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
        let moderator = SecurityContext::system();

        service
            .create_comment(
                storage,
                customer.clone(),
                CreateCommentInput {
                    target_type: "blog_post".to_string(),
                    target_id,
                    locale: "en".to_string(),
                    body: test_document("first"),
                    parent_comment_id: None,
                    status: crate::dto::CommentStatus::Pending,
                },
            )
            .await
            .expect("initial comment should create the thread");

        service
            .set_thread_status_for_target(
                storage,
                moderator,
                "blog_post",
                target_id,
                crate::dto::CommentThreadStatus::Closed,
                1,
            )
            .await
            .expect("moderator should be able to close the thread");

        let err = service
            .create_comment(
                storage,
                customer,
                CreateCommentInput {
                    target_type: "blog_post".to_string(),
                    target_id,
                    locale: "en".to_string(),
                    body: test_document("second"),
                    parent_comment_id: None,
                    status: crate::dto::CommentStatus::Pending,
                },
            )
            .await
            .expect_err("closed thread must reject new comments");

        assert!(matches!(
            err,
            CommentsError::CommentThreadClosed {
                target_type,
                target_id: closed_target_id
            } if target_type == "blog_post" && closed_target_id == target_id
        ));
    }

    #[tokio::test]
    async fn only_moderators_can_create_an_already_moderated_comment() {
        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
        let target = Uuid::new_v4();

        for status in [
            crate::dto::CommentStatus::Approved,
            crate::dto::CommentStatus::Spam,
            crate::dto::CommentStatus::Trash,
        ] {
            let error = service
                .create_comment(
                    storage,
                    customer.clone(),
                    CreateCommentInput {
                        target_type: "blog_post".to_string(),
                        target_id: target,
                        locale: "en".to_string(),
                        body: test_document("not pre-approved"),
                        parent_comment_id: None,
                        status,
                    },
                )
                .await
                .expect_err("ordinary user cannot bypass pending moderation");
            assert!(matches!(error, CommentsError::Forbidden(_)));
        }

        let moderator = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let approved = service
            .create_comment(
                storage,
                moderator,
                CreateCommentInput {
                    target_type: "blog_post".to_string(),
                    target_id: target,
                    locale: "en".to_string(),
                    body: test_document("moderator approved"),
                    parent_comment_id: None,
                    status: crate::dto::CommentStatus::Approved,
                },
            )
            .await
            .expect("moderator may explicitly pre-approve");
        assert_eq!(approved.status, crate::dto::CommentStatus::Approved);
    }

    #[tokio::test]
    async fn ordinary_read_permissions_never_expose_other_users_or_moderation_queue() {
        use rustok_api::Permission;

        let service = setup_comments_service().await;
        let tenant = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant).unwrap();
        let target = Uuid::new_v4();
        let author_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let author = SecurityContext::from_permissions(
            UserRole::Customer,
            Some(author_id),
            [
                Permission::COMMENTS_CREATE,
                Permission::COMMENTS_READ,
                Permission::COMMENTS_LIST,
            ],
        );
        let other = SecurityContext::from_permissions(
            UserRole::Customer,
            Some(other_id),
            [Permission::COMMENTS_READ, Permission::COMMENTS_LIST],
        );
        let created = service
            .create_comment(
                storage,
                author.clone(),
                CreateCommentInput {
                    target_type: "blog_post".into(),
                    target_id: target,
                    locale: "en".into(),
                    body: test_document("private moderation text"),
                    parent_comment_id: None,
                    status: crate::dto::CommentStatus::Pending,
                },
            )
            .await
            .expect("comment created");
        assert_eq!(
            service
                .get_comment(storage, author, created.id, "en", None)
                .await
                .expect("own read")
                .id,
            created.id,
            "an author can inspect their own pending comment"
        );

        assert!(
            matches!(
                service
                    .get_comment(storage, other.clone(), created.id, "en", None)
                    .await,
                Err(CommentsError::CommentNotFound(_))
            ),
            "generic read is not an authorization to fetch someone else's pending comment"
        );

        let filter = ListCommentsFilter {
            locale: "en".into(),
            page: 1,
            per_page: 10,
        };
        assert!(matches!(
            service
                .list_comments_for_target(
                    storage,
                    other.clone(),
                    "blog_post",
                    target,
                    filter.clone(),
                    None
                )
                .await,
            Err(CommentsError::Forbidden(_))
        ));
        assert!(matches!(
            service
                .list_threads(
                    storage,
                    other.clone(),
                    crate::dto::ListThreadsFilter::default()
                )
                .await,
            Err(CommentsError::Forbidden(_))
        ));
        assert!(matches!(
            service
                .get_thread_detail(
                    storage,
                    other.clone(),
                    crate::dto::GetThreadDetailFilter {
                        thread_id: created.thread_id,
                        locale: "en".into(),
                        fallback_locale: None,
                        page: 1,
                        per_page: 10,
                    },
                )
                .await,
            Err(CommentsError::Forbidden(_))
        ));

        // The public port remains deliberately approved-only; a moderator may
        // still inspect and update the private queue.
        assert_eq!(
            crate::public_read::list_public_comments_for_target(
                &service.db,
                storage,
                "blog_post",
                target,
                filter,
                None,
            )
            .await
            .expect("approved-only projection")
            .1,
            0
        );
        let moderator = SecurityContext::system();
        assert_eq!(
            service
                .list_comments_for_target(
                    storage,
                    moderator.clone(),
                    "blog_post",
                    target,
                    ListCommentsFilter {
                        locale: "en".into(),
                        page: 1,
                        per_page: 10
                    },
                    None,
                )
                .await
                .expect("moderator queue")
                .1,
            1
        );

        service
            .set_comment_status(
                storage,
                moderator,
                created.id,
                crate::dto::CommentStatus::Approved,
                1,
                "en",
                None,
            )
            .await
            .expect("moderation must work");
        assert!(
            matches!(
                service
                    .get_comment(storage, other, created.id, "en", None)
                    .await,
                Err(CommentsError::CommentNotFound(_))
            ),
            "the Comments owner cannot infer whether an approved target is public"
        );
        assert_eq!(
            crate::public_read::list_public_comments_for_target(
                &service.db,
                storage,
                "blog_post",
                target,
                ListCommentsFilter {
                    locale: "en".into(),
                    page: 1,
                    per_page: 10
                },
                None,
            )
            .await
            .expect("public approved projection")
            .1,
            1
        );
    }

    #[tokio::test]
    async fn identical_comment_commands_replay_only_within_the_admitted_store() {
        use crate::dto::CommentStatus;
        use rustok_api::{PortActor, PortErrorKind};
        use rustok_outbox::{OutboxTransport, SysEventsMigration};
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        use std::{sync::Arc, time::Duration};

        let service = setup_comments_service().await;
        SysEventsMigration
            .up(&SchemaManager::new(&service.db))
            .await
            .unwrap();
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(service.db.clone())));
        let port = crate::ports::in_process_comments_thread_port(service.db.clone(), events);
        let first_store = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let second_store = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let actor = Uuid::new_v4();
        let request = CreateCommentInput {
            target_type: "blog_post".into(),
            target_id: Uuid::new_v4(),
            parent_comment_id: None,
            locale: "en".into(),
            body: test_document("Shared command"),
            status: CommentStatus::Pending,
        };
        let context = |storage: StorageScope| {
            storage
                .port_context(
                    PortActor::user(actor.to_string()),
                    "en",
                    "comment-scope-replay",
                )
                .with_claim("comments:create")
                .with_claim("comments:read")
                .with_role("admin")
                .with_deadline(Duration::from_secs(10))
        };
        let create = |storage| {
            port.create_comment(
                context(storage).with_idempotency_key("same-command"),
                request.clone(),
            )
        };
        let first = create(first_store).await.unwrap();
        let second = create(second_store).await.unwrap();
        assert_ne!(first.id, second.id);
        assert_ne!(first.thread_id, second.thread_id);
        assert_eq!((first.position, second.position), (1, 1));
        assert_eq!(create(first_store).await.unwrap().id, first.id);
        let foreign = port
            .get_comment(context(second_store), first.id, None)
            .await
            .unwrap_err();
        assert_eq!(foreign.kind, PortErrorKind::NotFound);
    }

    #[tokio::test]
    async fn public_comment_pages_use_owner_state_without_event_delivery() {
        use crate::dto::CommentStatus;
        use rustok_api::{PortActor, PortContext, PortErrorKind};
        use rustok_outbox::OutboxTransport;
        use std::{sync::Arc, time::Duration};

        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
        let target_id = Uuid::new_v4();
        let moderator = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let mut approved_ids = Vec::new();
        for (status, body) in [
            (CommentStatus::Approved, "first"),
            (CommentStatus::Pending, "private"),
            (CommentStatus::Approved, "second"),
            (CommentStatus::Spam, "spam"),
        ] {
            let item = service
                .create_comment(
                    storage,
                    moderator.clone(),
                    CreateCommentInput {
                        target_type: "blog_post".into(),
                        target_id,
                        locale: "en".into(),
                        body: test_document(body),
                        parent_comment_id: None,
                        status,
                    },
                )
                .await
                .expect("create fixture");
            if status == CommentStatus::Approved {
                approved_ids.push(item.id);
            }
        }

        // No event delivery or Blog projection runs. The selected owner port
        // still returns the exact approved-only page and total.
        let event_bus =
            TransactionalEventBus::new(Arc::new(OutboxTransport::new(service.db.clone())));
        let port = crate::ports::in_process_comments_thread_port(service.db.clone(), event_bus);
        let read = |page, per_page| {
            port.list_public_comments_for_target(
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::service("comment-reader"),
                    "en",
                    "public-comments-page",
                )
                .with_deadline(Duration::from_secs(10)),
                "blog_post".into(),
                target_id,
                ListCommentsFilter {
                    locale: "en".into(),
                    page,
                    per_page,
                },
                None,
            )
        };
        let (items, total) = read(0, 0).await.expect("normalized first page");
        assert_eq!(total, 2);
        assert_eq!(items[0].id, approved_ids[0]);
        let (items, total) = read(1, 10).await.expect("short first page");
        assert_eq!(total, 2);
        assert_eq!(
            items.iter().map(|item| item.id).collect::<Vec<_>>(),
            approved_ids
        );
        let (items, total) = read(1, 1).await.expect("full first page");
        assert_eq!(total, 2);
        assert_eq!(items[0].id, approved_ids[0]);
        let (items, total) = read(2, 1).await.expect("second page");
        assert_eq!(total, 2);
        assert_eq!(items[0].id, approved_ids[1]);
        let (items, total) = read(3, 1).await.expect("empty later page");
        assert!(items.is_empty());
        assert_eq!(total, 2);

        let error = read(u64::MAX, 2).await.expect_err("invalid page");
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "comments.validation");
        assert!(!error.retryable);

        service
            .set_comment_status(
                storage,
                moderator.clone(),
                approved_ids[0],
                CommentStatus::Trash,
                1,
                "en",
                None,
            )
            .await
            .expect("hide first");
        let (items, total) = read(1, 10).await.expect("current moderation state");
        assert_eq!(total, 1);
        assert_eq!(items[0].id, approved_ids[1]);
        service
            .delete_comment(storage, moderator, approved_ids[1], Some(1))
            .await
            .expect("delete second");
        let (items, total) = read(1, 10).await.expect("empty first page");
        assert!(items.is_empty());
        assert_eq!(total, 0);
    }

    #[tokio::test]
    async fn moderation_readers_reject_unrepresentable_sql_pages() {
        let service = setup_comments_service().await;
        let tenant = Uuid::new_v4();
        let storage = rustok_api::StorageScope::try_from(tenant).unwrap();
        let target = Uuid::new_v4();
        let moderator = SecurityContext::system();

        // Validate before looking up a thread: an invalid page must not be
        // reported as a missing thread or as a successful empty result.
        for (page, per_page) in [(1, u64::MAX), (u64::MAX, 2), (1 << 63, 2)] {
            let list = service
                .list_comments_for_target(
                    storage,
                    moderator.clone(),
                    "blog_post",
                    target,
                    ListCommentsFilter {
                        locale: "en".into(),
                        page,
                        per_page,
                    },
                    None,
                )
                .await;
            let threads = service
                .list_threads(
                    storage,
                    moderator.clone(),
                    crate::dto::ListThreadsFilter {
                        page,
                        per_page,
                        ..Default::default()
                    },
                )
                .await;
            let detail = service
                .get_thread_detail(
                    storage,
                    moderator.clone(),
                    crate::dto::GetThreadDetailFilter {
                        thread_id: Uuid::new_v4(),
                        locale: "en".into(),
                        fallback_locale: None,
                        page,
                        per_page,
                    },
                )
                .await;
            assert!(matches!(list, Err(CommentsError::Validation(_))));
            assert!(matches!(threads, Err(CommentsError::Validation(_))));
            assert!(matches!(detail, Err(CommentsError::Validation(_))));
        }
    }

    #[tokio::test]
    async fn rejects_empty_target_type() {
        let service = setup_comments_service().await;
        let tenant_id = Uuid::new_v4();
        let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));

        let err = service
            .create_comment(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                customer,
                CreateCommentInput {
                    target_type: "   ".to_string(),
                    target_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                    body: test_document("valid text"),
                    parent_comment_id: None,
                    status: crate::dto::CommentStatus::Pending,
                },
            )
            .await
            .expect_err("empty target_type must be rejected");

        assert!(
            matches!(err, CommentsError::Validation(msg) if msg.contains("target_type cannot be empty"))
        );
    }
}

fn normalize_locale(locale: &str) -> CommentsResult<String> {
    normalize_locale_code(locale)
        .ok_or_else(|| CommentsError::Validation("Invalid locale".to_string()))
}

fn comment_status_wire(status: crate::dto::CommentStatus) -> &'static str {
    match status {
        crate::dto::CommentStatus::Pending => "pending",
        crate::dto::CommentStatus::Approved => "approved",
        crate::dto::CommentStatus::Spam => "spam",
        crate::dto::CommentStatus::Trash => "trash",
    }
}

fn record_entrypoint(entry_point: &str) {
    metrics::record_module_entrypoint_call(MODULE, entry_point, LIBRARY_PATH);
}

fn record_operation_result<T>(operation: &str, started: Instant, result: &CommentsResult<T>) {
    metrics::record_span_duration(operation, started.elapsed().as_secs_f64());
    if let Err(error) = result {
        metrics::record_span_error(operation, error.kind());
        metrics::record_module_error(MODULE, error.kind(), error.severity());
    }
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

    let requested = normalize_locale(requested_locale)?;
    let fallback = fallback_locale.map(normalize_locale).transpose()?;
    let resolved =
        resolve_by_locale_with_fallback(&bodies, &requested, fallback.as_deref(), |body| {
            body.locale.as_str()
        });
    let chosen = resolved.item.cloned().unwrap_or_else(|| bodies[0].clone());
    Ok(ResolvedBody {
        effective_locale: resolved.effective_locale,
        body: chosen.body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_body_prefers_requested_locale() {
        let now = Utc::now().into();
        let resolved = resolve_body(
            vec![
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                    body: test_body_json("Hello"),
                    created_at: now,
                    updated_at: now,
                },
                comment_body::Model {
                    id: Uuid::new_v4(),
                    comment_id: Uuid::new_v4(),
                    locale: "ru".to_string(),
                    body: test_body_json("Привет"),
                    created_at: now,
                    updated_at: now,
                },
            ],
            "ru",
            Some("en"),
        )
        .expect("body should resolve");

        assert_eq!(resolved.effective_locale, "ru");
        assert_eq!(resolved.body, test_body_json("Привет"));
    }
}
