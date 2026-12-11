use std::sync::Arc;

use crate::NotificationSourceRegistry;
use sea_orm::{ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::candidate::NotificationRecipientPolicy;
use crate::entities::notification;
use crate::error::{NotificationError, NotificationResult};
use crate::inbox::{
    DEFAULT_NOTIFICATION_INBOX_PAGE_SIZE, MAX_NOTIFICATION_INBOX_PAGE_SIZE,
    NotificationInboxOpenService, NotificationInboxPage, decode_inbox_cursor,
};
use crate::model::NotificationState;

pub const MAX_NOTIFICATION_INBOX_GROUP_KEY_BYTES: usize = 191;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationInboxGroupListRequest {
    pub tenant_id: Uuid,
    pub recipient_id: Uuid,
    pub group_key: String,
    #[serde(default)]
    pub state: Option<NotificationState>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: u16,
}

impl NotificationInboxGroupListRequest {
    pub fn bounded_limit(&self) -> u64 {
        let requested = if self.limit == 0 {
            DEFAULT_NOTIFICATION_INBOX_PAGE_SIZE
        } else {
            self.limit
        };
        u64::from(requested.min(MAX_NOTIFICATION_INBOX_PAGE_SIZE))
    }
}

/// Lists one exact group through the shared visible-page owner. Hidden rows
/// neither consume public page capacity nor influence continuation metadata.
#[derive(Clone)]
pub struct NotificationInboxGroupListService {
    open: NotificationInboxOpenService,
}

impl NotificationInboxGroupListService {
    pub fn new(
        db: DatabaseConnection,
        registry: Arc<NotificationSourceRegistry>,
        policy: Arc<dyn NotificationRecipientPolicy>,
    ) -> Self {
        Self {
            open: NotificationInboxOpenService::new(db, registry, policy),
        }
    }

    pub async fn list_page(
        &self,
        request: NotificationInboxGroupListRequest,
    ) -> NotificationResult<NotificationInboxPage> {
        validate_request(&request)?;
        let cursor = request
            .cursor
            .as_deref()
            .map(decode_inbox_cursor)
            .transpose()?;
        let limit = request.bounded_limit();

        let mut select = notification::Entity::find()
            .filter(notification::Column::TenantId.eq(request.tenant_id))
            .filter(notification::Column::RecipientId.eq(request.recipient_id))
            .filter(notification::Column::GroupKey.eq(request.group_key.as_str()));
        if let Some(state) = request.state {
            select = select.filter(notification::Column::State.eq(state));
        }
        if let Some(cursor) = cursor {
            select = select.filter(
                Condition::any()
                    .add(notification::Column::CreatedAt.lt(cursor.created_at.to_owned()))
                    .add(
                        Condition::all()
                            .add(notification::Column::CreatedAt.eq(cursor.created_at))
                            .add(notification::Column::Id.lt(cursor.id)),
                    ),
            );
        }

        self.open
            .visible_page(
                request.tenant_id,
                request.recipient_id,
                select,
                limit as usize,
            )
            .await
    }
}

fn validate_request(request: &NotificationInboxGroupListRequest) -> NotificationResult<()> {
    if request.tenant_id.is_nil() || request.recipient_id.is_nil() {
        return Err(NotificationError::Validation(
            "notification inbox group list identity must not be nil".to_string(),
        ));
    }
    validate_inbox_group_key(&request.group_key)
}

pub(crate) fn validate_inbox_group_key(group_key: &str) -> NotificationResult<()> {
    if group_key.is_empty()
        || group_key != group_key.trim()
        || group_key.len() > MAX_NOTIFICATION_INBOX_GROUP_KEY_BYTES
        || group_key.chars().any(char::is_control)
    {
        return Err(NotificationError::Validation(format!(
            "notification inbox group key must contain between 1 and {MAX_NOTIFICATION_INBOX_GROUP_KEY_BYTES} safe bytes"
        )));
    }
    Ok(())
}
