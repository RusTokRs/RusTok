use std::sync::Arc;

use crate::{
    NotificationPriority, NotificationSourceRegistry, NotificationSourceSlug,
    NotificationTemplateData, NotificationTemplateKey, NotificationTypeKey,
};
use chrono::{DateTime, FixedOffset};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr,
    EntityTrait, FromQueryResult, QueryFilter, Statement,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::candidate::NotificationRecipientPolicy;
use crate::entities::notification;
use crate::error::{NotificationError, NotificationResult};
use crate::inbox::{
    DEFAULT_NOTIFICATION_INBOX_PAGE_SIZE, InboxCursor, MAX_NOTIFICATION_INBOX_PAGE_SIZE,
    NotificationInboxItem, NotificationInboxOpenService, decode_inbox_cursor,
    encode_inbox_position_cursor,
};
use crate::inbox_group::MAX_NOTIFICATION_INBOX_GROUP_KEY_BYTES;
use crate::model::{NotificationPriorityValue, NotificationState};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationInboxGroupSummaryRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: u16,
}

impl NotificationInboxGroupSummaryRequest {
    pub fn bounded_limit(&self) -> u64 {
        let requested = if self.limit == 0 {
            DEFAULT_NOTIFICATION_INBOX_PAGE_SIZE
        } else {
            self.limit
        };
        u64::from(requested.min(MAX_NOTIFICATION_INBOX_PAGE_SIZE))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationInboxGroupSummary {
    pub group_key: String,
    pub item_count: u64,
    pub unread_count: u64,
    pub latest_item: NotificationInboxItem,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationInboxGroupSummaryPage {
    pub groups: Vec<NotificationInboxGroupSummary>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, FromQueryResult)]
struct StoredGroupSummary {
    latest_id: Uuid,
    group_key: String,
    latest_created_at: DateTime<FixedOffset>,
}

/// Lists one exact-recipient page of currently authorized group summaries.
///
/// Raw group positions are internal upper bounds, never public cursors. Every contributing
/// non-archived row must pass current recipient privacy and source authorization. The latest
/// visible row determines public ordering, cursor and lookahead; entirely hidden groups do not
/// affect the response. Work uses bounded keyset batches and a bounded result buffer. The
/// storefront port enforces a request deadline and never returns a partial aggregate.
#[derive(Clone)]
pub struct NotificationInboxGroupSummaryService {
    db: DatabaseConnection,
    open: NotificationInboxOpenService,
}

impl NotificationInboxGroupSummaryService {
    pub fn new(
        db: DatabaseConnection,
        registry: Arc<NotificationSourceRegistry>,
        policy: Arc<dyn NotificationRecipientPolicy>,
    ) -> Self {
        Self {
            db: db.clone(),
            open: NotificationInboxOpenService::new(db, registry, policy),
        }
    }

    pub async fn list_page(
        &self,
        request: NotificationInboxGroupSummaryRequest,
    ) -> NotificationResult<NotificationInboxGroupSummaryPage> {
        validate_request(&request)?;
        let cursor = request
            .cursor
            .as_deref()
            .map(decode_inbox_cursor)
            .transpose()?;
        let limit = request.bounded_limit() as usize;
        let keep = limit + 1;
        let mut groups: Vec<NotificationInboxGroupSummary> = Vec::with_capacity(keep);
        let mut raw_cursor: Option<InboxCursor> = None;

        'scan: loop {
            let rows = self.load_raw_page(&request, raw_cursor.as_ref()).await?;
            let complete = rows.len() < usize::from(MAX_NOTIFICATION_INBOX_PAGE_SIZE);
            for row in rows {
                validate_stored_summary(&row)?;
                let position = (&row.latest_created_at, row.latest_id);
                if raw_cursor
                    .as_ref()
                    .is_some_and(|previous| position >= (&previous.created_at, previous.id))
                {
                    return Err(NotificationError::CursorDidNotAdvance);
                }

                // Every visible row in this group is at or below its raw anchor.
                // Once the lookahead is full, later raw groups cannot outrank it.
                if groups.len() == keep
                    && groups
                        .last()
                        .is_some_and(|last| position <= summary_position(last))
                {
                    break 'scan;
                }
                raw_cursor = Some(InboxCursor {
                    created_at: row.latest_created_at.to_owned(),
                    id: row.latest_id,
                });
                let Some(summary) = self.visible_summary(&request, row).await? else {
                    continue;
                };
                if cursor.as_ref().is_some_and(|after| {
                    summary_position(&summary) >= (&after.created_at, after.id)
                }) {
                    continue;
                }
                // A concurrent state change can move a raw group behind the scan.
                // Do not emit duplicate group identities in the same response.
                if groups
                    .iter()
                    .any(|existing| existing.group_key == summary.group_key)
                {
                    continue;
                }
                groups.push(summary);
                groups.sort_unstable_by(|left, right| {
                    summary_position(right).cmp(&summary_position(left))
                });
                groups.truncate(keep);
            }
            if complete {
                break;
            }
        }

        let has_more = groups.len() > limit;
        groups.truncate(limit);
        let next_cursor = has_more
            .then(|| {
                groups.last().map(|group| {
                    encode_summary_cursor(&group.latest_item.created_at, group.latest_item.id)
                })
            })
            .flatten();

        Ok(NotificationInboxGroupSummaryPage {
            groups,
            next_cursor,
            has_more,
        })
    }

    async fn load_raw_page(
        &self,
        request: &NotificationInboxGroupSummaryRequest,
        cursor: Option<&InboxCursor>,
    ) -> NotificationResult<Vec<StoredGroupSummary>> {
        let query_limit = i64::from(MAX_NOTIFICATION_INBOX_PAGE_SIZE);
        let backend = self.db.get_database_backend();
        let statement = match (backend, cursor) {
            (DatabaseBackend::Postgres, None) => Statement::from_sql_and_values(
                backend,
                POSTGRES_FIRST_PAGE,
                vec![
                    request.tenant_id.into(),
                    request.recipient_id.into(),
                    query_limit.into(),
                ],
            ),
            (DatabaseBackend::Postgres, Some(cursor)) => Statement::from_sql_and_values(
                backend,
                POSTGRES_CURSOR_PAGE,
                vec![
                    request.tenant_id.into(),
                    request.recipient_id.into(),
                    cursor.created_at.to_owned().into(),
                    cursor.id.into(),
                    query_limit.into(),
                ],
            ),
            (DatabaseBackend::Sqlite, None) => Statement::from_sql_and_values(
                backend,
                SQLITE_FIRST_PAGE,
                vec![
                    request.tenant_id.into(),
                    request.recipient_id.into(),
                    query_limit.into(),
                ],
            ),
            (DatabaseBackend::Sqlite, Some(cursor)) => Statement::from_sql_and_values(
                backend,
                SQLITE_CURSOR_PAGE,
                vec![
                    request.tenant_id.into(),
                    request.recipient_id.into(),
                    cursor.created_at.to_owned().into(),
                    cursor.created_at.to_owned().into(),
                    cursor.id.into(),
                    query_limit.into(),
                ],
            ),
            (backend, _) => {
                return Err(DbErr::Custom(format!(
                    "notification group summaries do not support database backend {backend:?}"
                ))
                .into());
            }
        };

        let query_rows = self.db.query_all_raw(statement).await?;
        Ok(query_rows
            .iter()
            .map(|row| StoredGroupSummary::from_query_result(row, ""))
            .collect::<Result<Vec<_>, DbErr>>()?)
    }

    async fn visible_summary(
        &self,
        request: &NotificationInboxGroupSummaryRequest,
        row: StoredGroupSummary,
    ) -> NotificationResult<Option<NotificationInboxGroupSummary>> {
        let mut latest_item = None;
        let mut item_count = 0u64;
        let mut unread_count = 0u64;
        let select = notification::Entity::find()
            .filter(notification::Column::GroupKey.eq(row.group_key.as_str()))
            .filter(notification::Column::State.ne(NotificationState::Archived))
            // Retain the raw candidate's upper bound while scanning its members.
            .filter(
                Condition::any()
                    .add(notification::Column::CreatedAt.lt(row.latest_created_at.to_owned()))
                    .add(
                        Condition::all()
                            .add(
                                notification::Column::CreatedAt
                                    .eq(row.latest_created_at.to_owned()),
                            )
                            .add(notification::Column::Id.lte(row.latest_id)),
                    ),
            );
        self.open
            .scan_authorized_rows(request.tenant_id, request.recipient_id, select, |stored| {
                item_count = item_count
                    .checked_add(1)
                    .ok_or(NotificationError::InvalidDescriptor)?;
                if stored.state == NotificationState::Unread {
                    unread_count = unread_count
                        .checked_add(1)
                        .ok_or(NotificationError::InvalidDescriptor)?;
                }
                if latest_item.is_none() {
                    latest_item = Some(materialize_item(stored)?);
                }
                Ok(true)
            })
            .await?;

        Ok(
            latest_item.map(|latest_item| NotificationInboxGroupSummary {
                group_key: row.group_key,
                item_count,
                unread_count,
                latest_item,
            }),
        )
    }
}

fn summary_position(group: &NotificationInboxGroupSummary) -> (&DateTime<FixedOffset>, Uuid) {
    (&group.latest_item.created_at, group.latest_item.id)
}

fn validate_request(request: &NotificationInboxGroupSummaryRequest) -> NotificationResult<()> {
    if request.tenant_id.is_nil() || request.recipient_id.is_nil() {
        return Err(NotificationError::Validation(
            "notification inbox group summary identity must not be nil".to_string(),
        ));
    }
    Ok(())
}

fn validate_stored_summary(row: &StoredGroupSummary) -> NotificationResult<()> {
    if row.latest_id.is_nil()
        || row.group_key.is_empty()
        || row.group_key != row.group_key.trim()
        || row.group_key.len() > MAX_NOTIFICATION_INBOX_GROUP_KEY_BYTES
        || row.group_key.chars().any(char::is_control)
    {
        return Err(NotificationError::InvalidDescriptor);
    }
    Ok(())
}

fn encode_summary_cursor(created_at: &DateTime<FixedOffset>, id: Uuid) -> String {
    encode_inbox_position_cursor(created_at, id)
}

fn materialize_item(stored: notification::Model) -> NotificationResult<NotificationInboxItem> {
    Ok(NotificationInboxItem {
        id: stored.id,
        source: NotificationSourceSlug::new(stored.source_slug)
            .map_err(|_| NotificationError::InvalidDescriptor)?,
        notification_type: NotificationTypeKey::new(stored.notification_type)
            .map_err(|_| NotificationError::InvalidDescriptor)?,
        template_key: NotificationTemplateKey::new(stored.template_key)
            .map_err(|_| NotificationError::InvalidDescriptor)?,
        actor_id: stored.actor_id,
        priority: priority_from_value(stored.priority),
        state: stored.state,
        template_data: serde_json::from_value::<NotificationTemplateData>(
            stored.template_data_json,
        )?,
        seen_at: stored.seen_at,
        read_at: stored.read_at,
        archived_at: stored.archived_at,
        created_at: stored.created_at,
    })
}

const fn priority_from_value(value: NotificationPriorityValue) -> NotificationPriority {
    match value {
        NotificationPriorityValue::Low => NotificationPriority::Low,
        NotificationPriorityValue::Normal => NotificationPriority::Normal,
        NotificationPriorityValue::High => NotificationPriority::High,
        NotificationPriorityValue::Urgent => NotificationPriority::Urgent,
    }
}

const POSTGRES_FIRST_PAGE: &str = r#"
SELECT
    latest.id AS latest_id,
    latest.group_key AS group_key,
    latest.created_at AS latest_created_at
FROM notifications latest
WHERE latest.tenant_id = $1
  AND latest.recipient_id = $2
  AND latest.group_key IS NOT NULL
  AND latest.state <> 'archived'
  AND NOT EXISTS (
      SELECT 1
      FROM notifications newer
      WHERE newer.tenant_id = latest.tenant_id
        AND newer.recipient_id = latest.recipient_id
        AND newer.group_key = latest.group_key
        AND newer.state <> 'archived'
        AND (
            newer.created_at > latest.created_at
            OR (newer.created_at = latest.created_at AND newer.id > latest.id)
        )
  )
ORDER BY latest.created_at DESC, latest.id DESC
LIMIT $3
"#;

const POSTGRES_CURSOR_PAGE: &str = r#"
SELECT
    latest.id AS latest_id,
    latest.group_key AS group_key,
    latest.created_at AS latest_created_at
FROM notifications latest
WHERE latest.tenant_id = $1
  AND latest.recipient_id = $2
  AND latest.group_key IS NOT NULL
  AND latest.state <> 'archived'
  AND (
      latest.created_at < $3
      OR (latest.created_at = $3 AND latest.id < $4)
  )
  AND NOT EXISTS (
      SELECT 1
      FROM notifications newer
      WHERE newer.tenant_id = latest.tenant_id
        AND newer.recipient_id = latest.recipient_id
        AND newer.group_key = latest.group_key
        AND newer.state <> 'archived'
        AND (
            newer.created_at > latest.created_at
            OR (newer.created_at = latest.created_at AND newer.id > latest.id)
        )
  )
ORDER BY latest.created_at DESC, latest.id DESC
LIMIT $5
"#;

const SQLITE_FIRST_PAGE: &str = r#"
SELECT
    latest.id AS latest_id,
    latest.group_key AS group_key,
    latest.created_at AS latest_created_at
FROM notifications latest
WHERE latest.tenant_id = ?
  AND latest.recipient_id = ?
  AND latest.group_key IS NOT NULL
  AND latest.state <> 'archived'
  AND NOT EXISTS (
      SELECT 1
      FROM notifications newer
      WHERE newer.tenant_id = latest.tenant_id
        AND newer.recipient_id = latest.recipient_id
        AND newer.group_key = latest.group_key
        AND newer.state <> 'archived'
        AND (
            newer.created_at > latest.created_at
            OR (newer.created_at = latest.created_at AND newer.id > latest.id)
        )
  )
ORDER BY latest.created_at DESC, latest.id DESC
LIMIT ?
"#;

const SQLITE_CURSOR_PAGE: &str = r#"
SELECT
    latest.id AS latest_id,
    latest.group_key AS group_key,
    latest.created_at AS latest_created_at
FROM notifications latest
WHERE latest.tenant_id = ?
  AND latest.recipient_id = ?
  AND latest.group_key IS NOT NULL
  AND latest.state <> 'archived'
  AND (
      latest.created_at < ?
      OR (latest.created_at = ? AND latest.id < ?)
  )
  AND NOT EXISTS (
      SELECT 1
      FROM notifications newer
      WHERE newer.tenant_id = latest.tenant_id
        AND newer.recipient_id = latest.recipient_id
        AND newer.group_key = latest.group_key
        AND newer.state <> 'archived'
        AND (
            newer.created_at > latest.created_at
            OR (newer.created_at = latest.created_at AND newer.id > latest.id)
        )
  )
ORDER BY latest.created_at DESC, latest.id DESC
LIMIT ?
"#;
