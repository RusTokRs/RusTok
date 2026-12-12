use crate::core::creation::{self, CreationScope, JournalError};
use crate::model::BlogPostDraft;

fn storage_key(scope: CreationScope) -> String {
    format!(
        "rustok:blog:create:leptos:{}:{}",
        scope.tenant_id, scope.actor_id
    )
}

pub(crate) fn load(scope: CreationScope) -> Result<Option<BlogPostDraft>, JournalError> {
    read(&storage_key(scope))?
        .map(|raw| creation::decode(scope, &raw))
        .transpose()
}

/// A stale editor cannot replace the record of another creation in this tab.
pub(crate) fn retain(
    scope: CreationScope,
    draft: &BlogPostDraft,
    retry: bool,
) -> Result<(), JournalError> {
    let saved = load(scope)?;
    match (retry, saved) {
        (true, Some(saved)) if saved == *draft => Ok(()),
        (false, None) => {
            let encoded = creation::encode(scope, draft)?;
            write(&storage_key(scope), Some(&encoded))?;
            if load(scope)?.as_ref() == Some(draft) {
                Ok(())
            } else {
                Err(JournalError::Changed)
            }
        }
        _ => Err(JournalError::Changed),
    }
}

pub(crate) fn clear(scope: CreationScope, draft: &BlogPostDraft) -> Result<(), JournalError> {
    if load(scope)?.as_ref() != Some(draft) {
        return Err(JournalError::Changed);
    }
    write(&storage_key(scope), None)
}

fn read(_key: &str) -> Result<Option<String>, JournalError> {
    #[cfg(target_arch = "wasm32")]
    {
        leptos_use::storage::StorageType::Session
            .into_storage()
            .map_err(|_| JournalError::Unavailable)?
            .ok_or(JournalError::Unavailable)?
            .get_item(_key)
            .map_err(|_| JournalError::Unavailable)
    }
    #[cfg(not(target_arch = "wasm32"))]
    Err(JournalError::Unavailable)
}

fn write(_key: &str, _value: Option<&str>) -> Result<(), JournalError> {
    #[cfg(target_arch = "wasm32")]
    {
        let storage = leptos_use::storage::StorageType::Session
            .into_storage()
            .map_err(|_| JournalError::Unavailable)?
            .ok_or(JournalError::Unavailable)?;
        match _value {
            Some(value) => storage.set_item(_key, value),
            None => storage.remove_item(_key),
        }
        .map_err(|_| JournalError::Unavailable)
    }
    #[cfg(not(target_arch = "wasm32"))]
    Err(JournalError::Unavailable)
}

fn edit_key(scope: CreationScope, post_id: uuid::Uuid) -> String {
    format!(
        "rustok:blog:edit:leptos:{}:{}:{}",
        scope.tenant_id, scope.actor_id, post_id
    )
}

pub(crate) fn load_edit(
    scope: CreationScope,
    post_id: uuid::Uuid,
) -> Result<Option<creation::PendingEdit>, JournalError> {
    read(&edit_key(scope, post_id))?
        .map(|raw| creation::decode_edit(scope, post_id, &raw))
        .transpose()
}

pub(crate) fn retain_edit(
    scope: CreationScope,
    edit: &creation::PendingEdit,
    retry: bool,
) -> Result<(), JournalError> {
    let saved = load_edit(scope, edit.post_id)?;
    match (retry, saved) {
        (true, Some(saved)) if saved == *edit => Ok(()),
        (false, None) => {
            let encoded = creation::encode_edit(scope, edit)?;
            write(&edit_key(scope, edit.post_id), Some(&encoded))?;
            if load_edit(scope, edit.post_id)?.as_ref() == Some(edit) {
                Ok(())
            } else {
                Err(JournalError::Changed)
            }
        }
        _ => Err(JournalError::Changed),
    }
}

pub(crate) fn clear_edit(
    scope: CreationScope,
    edit: &creation::PendingEdit,
) -> Result<(), JournalError> {
    if load_edit(scope, edit.post_id)?.as_ref() != Some(edit) {
        return Err(JournalError::Changed);
    }
    let key = edit_key(scope, edit.post_id);
    write(&key, None)?;
    if read(&key)?.is_some() {
        return Err(JournalError::Changed);
    }
    Ok(())
}

fn moderation_key(scope: CreationScope, post_id: &str) -> String {
    format!(
        "rustok:blog:moderation:leptos:{}:{}:{}",
        scope.tenant_id, scope.actor_id, post_id
    )
}

// Post creation/editing still have their own tab journal. Moderation uses the
// shared persistent browser adapter; domain encoding and scope stay Blog-owned.
use rustok_ui_leptos::retained_journal as persistent;

fn persistent_error(error: persistent::JournalError) -> JournalError {
    match error {
        persistent::JournalError::Unavailable => JournalError::Unavailable,
        persistent::JournalError::Invalid => JournalError::Invalid,
        persistent::JournalError::Changed => JournalError::Changed,
    }
}

fn decode_persistent(
    scope: CreationScope,
    post_id: &str,
    raw: &str,
) -> Result<crate::core::ModerationRequest, persistent::JournalError> {
    crate::core::decode_moderation(scope, post_id, raw).map_err(|error| match error {
        JournalError::Unavailable => persistent::JournalError::Unavailable,
        JournalError::Invalid => persistent::JournalError::Invalid,
        JournalError::Changed => persistent::JournalError::Changed,
    })
}

pub(crate) async fn load_moderation(
    scope: CreationScope,
    post_id: &str,
) -> Result<Option<crate::core::ModerationRequest>, JournalError> {
    persistent::load(&moderation_key(scope, post_id), |raw| {
        decode_persistent(scope, post_id, raw)
    })
    .await
    .map_err(persistent_error)
}

pub(crate) async fn retain_moderation(
    scope: CreationScope,
    request: &crate::core::ModerationRequest,
    retry: bool,
) -> Result<(), JournalError> {
    let post_id = request.post_id().ok_or(JournalError::Invalid)?;
    let raw = crate::core::encode_moderation(scope, request)?;
    persistent::retain(
        &moderation_key(scope, post_id),
        request,
        &raw,
        retry,
        |raw| decode_persistent(scope, post_id, raw),
    )
    .await
    .map_err(persistent_error)
}

pub(crate) async fn clear_moderation(
    scope: CreationScope,
    request: &crate::core::ModerationRequest,
) -> Result<(), JournalError> {
    let post_id = request.post_id().ok_or(JournalError::Invalid)?;
    persistent::clear(&moderation_key(scope, post_id), request, |raw| {
        decode_persistent(scope, post_id, raw)
    })
    .await
    .map_err(persistent_error)
}
