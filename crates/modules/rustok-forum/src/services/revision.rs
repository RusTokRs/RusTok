use std::collections::HashMap;

use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, IsolationLevel, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::Resource;
use rustok_core::SecurityContext;

use crate::dto::{ReplyRevisionResponse, TopicRevisionResponse};
use crate::entities::{forum_relation_revision, forum_reply_revision, forum_topic_revision};
use crate::error::{ForumError, ForumResult};
use crate::mentions::{ForumContentTarget, ForumContentTargetKind};
use crate::services::rbac::enforce_history_scope;

const MAX_REVISION_PAGE_SIZE: u64 = 100;

pub(super) type LocalizedQuoteRevisionIds = HashMap<(Uuid, String), i64>;

/// Read localized content and its relation revision within one database snapshot.
/// Do not extend this transaction to host ports or unrelated projections.
pub(super) async fn begin_localized_quote_read(
    db: &DatabaseConnection,
) -> ForumResult<DatabaseTransaction> {
    match db.get_database_backend() {
        DatabaseBackend::Postgres => Ok(db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), Some(AccessMode::ReadOnly))
            .await?),
        DatabaseBackend::Sqlite => Ok(db.begin().await?),
        backend => Err(ForumError::Validation(format!(
            "Forum localized quote reads do not support database backend {backend:?}"
        ))),
    }
}

/// One bounded query per detail/page, not one query per post. Content-capture
/// and relation materialization commit together under the same owner scope.
/// The ID identifies the displayed relation revision; it is not publication
/// proof or an authorization grant. The exact quote resolver checks both.
pub(super) async fn localized_quote_revision_ids_in(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    kind: ForumContentTargetKind,
    target_ids: &[Uuid],
) -> ForumResult<LocalizedQuoteRevisionIds> {
    if target_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let kind = match kind {
        ForumContentTargetKind::Topic => "topic",
        ForumContentTargetKind::Reply => "reply",
    };
    let rows = forum_relation_revision::Entity::find()
        .select_only()
        .column(forum_relation_revision::Column::TargetId)
        .column(forum_relation_revision::Column::Locale)
        .column_as(forum_relation_revision::Column::RevisionId.max(), "quote_revision_id")
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq(kind))
        .filter(forum_relation_revision::Column::TargetId.is_in(target_ids.to_vec()))
        .group_by(forum_relation_revision::Column::TargetId)
        .group_by(forum_relation_revision::Column::Locale)
        .into_tuple::<(Uuid, String, i64)>()
        .all(txn)
        .await?;
    Ok(rows.into_iter().map(|(id, locale, revision)| ((id, locale), revision)).collect())
}

pub struct RevisionService {
    db: DatabaseConnection,
}

impl RevisionService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Return the exact current Forum-owned topic revision used by consumers
    /// that need a stable owner revision. Callers must authorize topic access
    /// before exposing this value outside the Forum owner boundary.
    pub async fn current_topic_revision(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
    ) -> ForumResult<u64> {
        Self::current_topic_revision_in(&self.db, tenant_id, topic_id).await
    }

    /// Return the exact current Forum-owned reply revision. Authorization stays
    /// with the caller because this service owns revision state, not visibility.
    pub async fn current_reply_revision(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
    ) -> ForumResult<u64> {
        Self::current_reply_revision_in(&self.db, tenant_id, reply_id).await
    }

    /// Exact persisted relation-revision ID used by quote references. This is
    /// NOT `current_topic_revision`/`current_reply_revision`: those are the
    /// content version used by reactions, not the global relation primary key.
    /// The caller must authorize the selected topic or approved reply through
    /// its audience owner before exposing this ID.
    pub async fn current_quote_revision(
        &self,
        tenant_id: Uuid,
        target: ForumContentTarget,
        locale: &str,
    ) -> ForumResult<Option<i64>> {
        let kind = match target.kind() {
            ForumContentTargetKind::Topic => "topic",
            ForumContentTargetKind::Reply => "reply",
        };
        Ok(forum_relation_revision::Entity::find()
            .select_only()
            .column(forum_relation_revision::Column::RevisionId)
            .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
            .filter(forum_relation_revision::Column::TargetKind.eq(kind))
            .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
            .filter(forum_relation_revision::Column::Locale.eq(locale))
            .order_by_desc(forum_relation_revision::Column::RevisionId)
            .into_tuple::<i64>()
            .one(&self.db)
            .await?)
    }

    pub async fn current_topic_revision_in<C: ConnectionTrait>(
        connection: &C,
        tenant_id: Uuid,
        topic_id: Uuid,
    ) -> ForumResult<u64> {
        let latest = forum_topic_revision::Entity::find()
            .select_only()
            .column(forum_topic_revision::Column::Id)
            .filter(forum_topic_revision::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_revision::Column::TopicId.eq(topic_id))
            .order_by_desc(forum_topic_revision::Column::Id)
            .into_tuple::<i64>()
            .one(connection)
            .await?;
        current_revision_after(latest)
    }

    pub async fn current_reply_revision_in<C: ConnectionTrait>(
        connection: &C,
        tenant_id: Uuid,
        reply_id: Uuid,
    ) -> ForumResult<u64> {
        let latest = forum_reply_revision::Entity::find()
            .select_only()
            .column(forum_reply_revision::Column::Id)
            .filter(forum_reply_revision::Column::TenantId.eq(tenant_id))
            .filter(forum_reply_revision::Column::ReplyId.eq(reply_id))
            .order_by_desc(forum_reply_revision::Column::Id)
            .into_tuple::<i64>()
            .one(connection)
            .await?;
        current_revision_after(latest)
    }

    /// Operator-only historical content, not a storefront audience read.
    #[instrument(skip(self, security))]
    pub async fn list_topic_revisions(
        &self,
        tenant_id: Uuid,
        topic_id: Uuid,
        locale: Option<&str>,
        limit: u64,
        security: SecurityContext,
    ) -> ForumResult<Vec<TopicRevisionResponse>> {
        enforce_history_scope(&security, Resource::ForumTopics)?;
        if tenant_id.is_nil() || topic_id.is_nil() {
            return Err(ForumError::relation_revision_unavailable());
        }

        let mut query = forum_topic_revision::Entity::find()
            .filter(forum_topic_revision::Column::TenantId.eq(tenant_id))
            .filter(forum_topic_revision::Column::TopicId.eq(topic_id));
        if let Some(locale) = locale {
            query = query.filter(forum_topic_revision::Column::Locale.eq(locale));
        }

        query
            .order_by_desc(forum_topic_revision::Column::Id)
            .limit(limit.clamp(1, MAX_REVISION_PAGE_SIZE))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|row| {
                Ok(TopicRevisionResponse {
                    id: row.id,
                    topic_id: row.topic_id,
                    locale: row.locale,
                    title: row.title,
                    slug: row.slug,
                    body: crate::richtext::project_stored_discussion(&row.body)?.view,
                    metadata: row.metadata,
                    revision_reason: row.revision_reason,
                    created_at: row.created_at.to_rfc3339(),
                })
            })
            .collect::<ForumResult<Vec<_>>>()
    }

    /// Operator-only historical content, not a storefront audience read.
    #[instrument(skip(self, security))]
    pub async fn list_reply_revisions(
        &self,
        tenant_id: Uuid,
        reply_id: Uuid,
        locale: Option<&str>,
        limit: u64,
        security: SecurityContext,
    ) -> ForumResult<Vec<ReplyRevisionResponse>> {
        enforce_history_scope(&security, Resource::ForumReplies)?;
        if tenant_id.is_nil() || reply_id.is_nil() {
            return Err(ForumError::relation_revision_unavailable());
        }

        let mut query = forum_reply_revision::Entity::find()
            .filter(forum_reply_revision::Column::TenantId.eq(tenant_id))
            .filter(forum_reply_revision::Column::ReplyId.eq(reply_id));
        if let Some(locale) = locale {
            query = query.filter(forum_reply_revision::Column::Locale.eq(locale));
        }

        query
            .order_by_desc(forum_reply_revision::Column::Id)
            .limit(limit.clamp(1, MAX_REVISION_PAGE_SIZE))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|row| {
                Ok(ReplyRevisionResponse {
                    id: row.id,
                    reply_id: row.reply_id,
                    locale: row.locale,
                    body: crate::richtext::project_stored_discussion(&row.body)?.view,
                    revision_reason: row.revision_reason,
                    created_at: row.created_at.to_rfc3339(),
                })
            })
            .collect::<ForumResult<Vec<_>>>()
    }
}

fn current_revision_after(latest: Option<i64>) -> ForumResult<u64> {
    match latest {
        None => Ok(1),
        Some(latest) => u64::try_from(latest)
            .ok()
            .and_then(|revision| revision.checked_add(1))
            .filter(|revision| *revision > 0)
            .ok_or_else(ForumError::relation_revision_unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        begin_localized_quote_read, current_revision_after, localized_quote_revision_ids_in,
    };
    use crate::mentions::ForumContentTargetKind;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use uuid::Uuid;

    #[tokio::test]
    async fn localized_revision_batch_is_scoped_and_keeps_captured_identity() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE forum_relation_revisions (
                revision_id INTEGER PRIMARY KEY, tenant_id TEXT NOT NULL,
                target_kind TEXT NOT NULL, target_id TEXT NOT NULL, locale TEXT NOT NULL
            )",
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let other = Uuid::new_v4();
        for (id, scope, kind, target, locale) in [
            (1_i64, tenant, "reply", first, "en"),
            (3, tenant, "reply", first, "en"),
            (4, tenant, "reply", first, "de"),
            (5, tenant, "reply", second, "en"),
            (6, other_tenant, "reply", first, "en"),
            (7, tenant, "topic", first, "en"),
            (8, tenant, "reply", other, "en"),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO forum_relation_revisions VALUES (?, ?, ?, ?, ?)",
                [id.into(), scope.into(), kind.into(), target.into(), locale.into()],
            )).await.unwrap();
        }
        let txn = begin_localized_quote_read(&db).await.unwrap();
        let captured = localized_quote_revision_ids_in(
            &txn, tenant, ForumContentTargetKind::Reply, &[first, second],
        ).await.unwrap();
        txn.commit().await.unwrap();
        assert_eq!(captured.len(), 3);
        assert_eq!(captured.get(&(first, "en".into())), Some(&3));
        assert_eq!(captured.get(&(first, "de".into())), Some(&4));
        assert_eq!(captured.get(&(second, "en".into())), Some(&5));
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_relation_revisions VALUES (?, ?, ?, ?, ?)",
            [9_i64.into(), tenant.into(), "reply".into(), first.into(), "en".into()],
        )).await.unwrap();
        let txn = begin_localized_quote_read(&db).await.unwrap();
        let refreshed = localized_quote_revision_ids_in(
            &txn, tenant, ForumContentTargetKind::Reply, &[first],
        ).await.unwrap();
        txn.commit().await.unwrap();
        assert_eq!(refreshed.get(&(first, "en".into())), Some(&9));
        assert_eq!(captured.get(&(first, "en".into())), Some(&3));
    }

    #[test]
    fn owner_revision_is_positive_and_advances_after_captured_history() {
        assert_eq!(current_revision_after(None).expect("initial revision"), 1);
        assert_eq!(
            current_revision_after(Some(41)).expect("advanced revision"),
            42
        );
        assert!(current_revision_after(Some(-1)).is_err());
        assert!(current_revision_after(Some(i64::MAX)).is_ok());
    }
}
