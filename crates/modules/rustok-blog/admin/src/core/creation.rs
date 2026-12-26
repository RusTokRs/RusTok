use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::BlogPostDraft;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreationScope {
    pub actor_id: Uuid,
    // Preserve existing browser journals and native command receipts.
    #[serde(rename = "tenant_id")]
    pub binding: Uuid,
}

impl CreationScope {
    pub fn matches_actor(self, actor: Option<&str>) -> bool {
        !self.binding.is_nil()
            && !self.actor_id.is_nil()
            && actor.and_then(|value| Uuid::parse_str(value).ok()) == Some(self.actor_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JournalError {
    Unavailable,
    Invalid,
    Changed,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreationRecord {
    version: u8,
    scope: CreationScope,
    draft: BlogPostDraft,
}

pub(crate) fn encode(scope: CreationScope, draft: &BlogPostDraft) -> Result<String, JournalError> {
    if draft.command_id.is_nil() || draft.version.is_some() {
        return Err(JournalError::Invalid);
    }
    serde_json::to_string(&CreationRecord {
        version: 1,
        scope,
        draft: draft.clone(),
    })
    .map_err(|_| JournalError::Invalid)
}

pub(crate) fn decode(scope: CreationScope, raw: &str) -> Result<BlogPostDraft, JournalError> {
    let record: CreationRecord = serde_json::from_str(raw).map_err(|_| JournalError::Invalid)?;
    if record.scope != scope {
        return Err(JournalError::Changed);
    }
    if record.version != 1 || record.draft.command_id.is_nil() || record.draft.version.is_some() {
        return Err(JournalError::Invalid);
    }
    Ok(record.draft)
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingEdit {
    pub post_id: Uuid,
    pub requested_locale: String,
    pub update: crate::model::BlogPostUpdate,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EditRecord {
    version: u8,
    scope: CreationScope,
    edit: PendingEdit,
}

fn validate_edit(edit: &PendingEdit) -> Result<(), JournalError> {
    if edit.post_id.is_nil()
        || edit.update.command_id.is_nil()
        || edit.update.version <= 0
        || edit.requested_locale.trim().is_empty()
        || edit
            .update
            .locale
            .as_ref()
            .is_some_and(|locale| locale != &edit.requested_locale)
    {
        return Err(JournalError::Invalid);
    }
    Ok(())
}

pub(crate) fn encode_edit(
    scope: CreationScope,
    edit: &PendingEdit,
) -> Result<String, JournalError> {
    validate_edit(edit)?;
    serde_json::to_string(&EditRecord {
        version: 1,
        scope,
        edit: edit.clone(),
    })
    .map_err(|_| JournalError::Invalid)
}

pub(crate) fn decode_edit(
    scope: CreationScope,
    post_id: Uuid,
    raw: &str,
) -> Result<PendingEdit, JournalError> {
    let record: EditRecord = serde_json::from_str(raw).map_err(|_| JournalError::Invalid)?;
    if record.scope != scope || record.edit.post_id != post_id {
        return Err(JournalError::Changed);
    }
    if record.version != 1 {
        return Err(JournalError::Invalid);
    }
    validate_edit(&record.edit)?;
    Ok(record.edit)
}
