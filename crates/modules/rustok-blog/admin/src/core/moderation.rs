use super::creation::{CreationScope, JournalError};
use crate::model::BlogModerationStatus;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Identifies one in-flight comment moderation command.
///
/// The comment and post identify the command's target; the UUID identifies this
/// particular attempt so a late completion cannot release or overwrite a newer
/// request that happens to target the same comment.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModerationRequest {
    id: Uuid,
    post_id: Option<String>,
    comment_id: String,
    expected_revision: String,
    status: BlogModerationStatus,
    locale: Option<String>,
}

impl ModerationRequest {
    pub(crate) fn new(
        post_id: Option<String>,
        comment_id: String,
        expected_revision: String,
        status: BlogModerationStatus,
        locale: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            post_id,
            comment_id,
            expected_revision,
            status,
            locale,
        }
    }

    pub fn command_id(&self) -> String {
        self.id.to_string()
    }

    pub fn comment_id(&self) -> &str {
        &self.comment_id
    }

    pub(crate) fn post_id(&self) -> Option<&str> {
        self.post_id.as_deref()
    }

    pub(crate) fn expected_revision(&self) -> &str {
        &self.expected_revision
    }

    pub(crate) fn status(&self) -> BlogModerationStatus {
        self.status
    }

    pub(crate) fn locale(&self) -> Option<String> {
        self.locale.clone()
    }

    pub fn can_start(current: Option<&Self>) -> bool {
        current.is_none()
    }

    pub fn matches_comment(&self, comment_id: &str) -> bool {
        self.comment_id.as_str() == comment_id
    }

    pub fn is_current(&self, current: Option<&Self>) -> bool {
        current.is_some_and(|current| current == self)
    }

    /// A reopened screen can retain the exact same command, but owns a new attempt epoch.
    pub(crate) fn is_current_attempt(
        &self,
        submitted_epoch: Uuid,
        current_epoch: Option<Uuid>,
        current: Option<&Self>,
    ) -> bool {
        current_epoch == Some(submitted_epoch) && self.is_current(current)
    }

    pub fn targets_post(&self, post_id: Option<&str>) -> bool {
        self.post_id.as_deref() == post_id
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ModerationRecord {
    scope: CreationScope,
    request: ModerationRequest,
}

pub(crate) fn moderation_post_id(value: Option<String>) -> Option<String> {
    value
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
        .filter(|id| !id.is_nil())
        .map(|id| id.to_string())
}

pub(crate) fn encode_moderation(
    scope: CreationScope,
    request: &ModerationRequest,
) -> Result<String, JournalError> {
    if scope.actor_id.is_nil()
        || scope.tenant_id.is_nil()
        || request.id.is_nil()
        || request.post_id.is_none()
        || !request
            .expected_revision
            .parse::<i64>()
            .is_ok_and(|value| value > 0 && value.to_string() == request.expected_revision)
        || moderation_post_id(request.post_id.clone()) != request.post_id
        || moderation_post_id(Some(request.comment_id.clone())).as_deref()
            != Some(request.comment_id())
    {
        return Err(JournalError::Invalid);
    }
    serde_json::to_string(&ModerationRecord {
        scope,
        request: request.clone(),
    })
    .map_err(|_| JournalError::Invalid)
}

pub(crate) fn decode_moderation(
    scope: CreationScope,
    post_id: &str,
    raw: &str,
) -> Result<ModerationRequest, JournalError> {
    let record: ModerationRecord = serde_json::from_str(raw).map_err(|_| JournalError::Invalid)?;
    if record.scope != scope || !record.request.targets_post(Some(post_id)) {
        return Err(JournalError::Changed);
    }
    encode_moderation(scope, &record.request)?;
    Ok(record.request)
}

/// Provenance of a rendered queue. No credentials are serialized with the page.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ModerationQueueKey {
    pub post_id: Option<String>,
    pub actor_id: Option<String>,
    pub tenant: Option<String>,
    pub page: u64,
    pub generation: u64,
}

impl ModerationQueueKey {
    pub(crate) fn new(
        post_id: Option<String>,
        principal: super::EditorPrincipal,
        page: u64,
        generation: u64,
    ) -> Self {
        Self {
            post_id: moderation_post_id(post_id),
            actor_id: principal.actor_id,
            tenant: principal.tenant,
            page: page.max(1),
            generation,
        }
    }

    pub(crate) fn corrected_page(&self, per_page: u64, total: u64) -> u64 {
        super::moderation_page_view(self.page, per_page, total).current_page
    }
}
