use crate::core::{ModerationScope, RetainedModeration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JournalError { Unavailable, Invalid, Changed }

fn key(scope: ModerationScope) -> String {
    format!("rustok:comments:moderation:leptos:v1:{}:{}", scope.tenant_id, scope.actor_id)
}

fn decode(scope: ModerationScope, raw: &str) -> Result<RetainedModeration, JournalError> {
    let request: RetainedModeration = serde_json::from_str(raw).map_err(|_| JournalError::Invalid)?;
    if !request.valid_for(scope) { return Err(JournalError::Invalid); }
    Ok(request)
}

pub(crate) fn load(scope: ModerationScope) -> Result<Option<RetainedModeration>, JournalError> {
    read(&key(scope))?.map(|raw| decode(scope, &raw)).transpose()
}

pub(crate) fn retain(request: &RetainedModeration, retry: bool) -> Result<(), JournalError> {
    let scope = request.scope;
    if !request.valid_for(scope) { return Err(JournalError::Invalid); }
    match (retry, load(scope)?) {
        (true, Some(saved)) if &saved == request => Ok(()),
        (false, None) => {
            let raw = serde_json::to_string(request).map_err(|_| JournalError::Invalid)?;
            write(&key(scope), Some(&raw))?;
            if load(scope)?.as_ref() == Some(request) { Ok(()) } else { Err(JournalError::Changed) }
        }
        _ => Err(JournalError::Changed),
    }
}

pub(crate) fn clear(request: &RetainedModeration) -> Result<(), JournalError> {
    if load(request.scope)?.as_ref() != Some(request) { return Err(JournalError::Changed); }
    let key = key(request.scope);
    write(&key, None)?;
    if read(&key)?.is_some() { return Err(JournalError::Changed); }
    Ok(())
}

fn read(_key: &str) -> Result<Option<String>, JournalError> {
    #[cfg(target_arch = "wasm32")]
    {
        leptos_use::storage::StorageType::Session.into_storage()
            .map_err(|_| JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?
            .get_item(_key).map_err(|_| JournalError::Unavailable)
    }
    #[cfg(not(target_arch = "wasm32"))]
    Err(JournalError::Unavailable)
}

fn write(_key: &str, _value: Option<&str>) -> Result<(), JournalError> {
    #[cfg(target_arch = "wasm32")]
    {
        let storage = leptos_use::storage::StorageType::Session.into_storage()
            .map_err(|_| JournalError::Unavailable)?.ok_or(JournalError::Unavailable)?;
        match _value {
            Some(value) => storage.set_item(_key, value),
            None => storage.remove_item(_key),
        }.map_err(|_| JournalError::Unavailable)
    }
    #[cfg(not(target_arch = "wasm32"))]
    Err(JournalError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{ModerationCommand, ModerationSession, SetCommentStatusCommand, SetThreadStatusCommand};
    use rustok_comments::{CommentStatus, CommentThreadStatus};
    use uuid::Uuid;

    #[test]
    fn journal_roundtrip_binds_actor_tenant_revision_and_locale() {
        let scope = ModerationScope { tenant_id: Uuid::new_v4(), actor_id: Uuid::new_v4() };
        let request = RetainedModeration::new(
            ModerationSession { scope, fallback_locale: "en".into() },
            SetCommentStatusCommand::new(Uuid::new_v4().to_string(), i64::MAX, CommentStatus::Spam, "ru".into()),
        );
        let raw = serde_json::to_string(&request).unwrap();
        assert_eq!(decode(scope, &raw).unwrap(), request);
        assert!(decode(ModerationScope { actor_id: Uuid::new_v4(), ..scope }, &raw).is_err());
        assert!(decode(ModerationScope { tenant_id: Uuid::new_v4(), ..scope }, &raw).is_err());
        let mut invalid = request.clone();
        if let ModerationCommand::Comment(command) = &mut invalid.command {
            command.expected_revision = 0;
        } else {
            panic!("expected comment decision");
        }
        assert!(decode(scope, &serde_json::to_string(&invalid).unwrap()).is_err());
        invalid = request.clone();
        invalid.command_id = Uuid::nil();
        assert!(decode(scope, &serde_json::to_string(&invalid).unwrap()).is_err());
        assert_ne!(key(scope), key(ModerationScope { tenant_id: Uuid::new_v4(), ..scope }));
    }

    #[test]
    fn thread_decision_roundtrip_is_disjoint_from_comment_decisions() {
        let scope = ModerationScope { tenant_id: Uuid::new_v4(), actor_id: Uuid::new_v4() };
        let request = RetainedModeration::new_thread(
            ModerationSession { scope, fallback_locale: "en".into() },
            SetThreadStatusCommand::new(Uuid::new_v4().to_string(), CommentThreadStatus::Closed, i64::MAX),
        );
        let raw = serde_json::to_string(&request).unwrap();
        assert_eq!(decode(scope, &raw).unwrap(), request);
        let mut mixed = serde_json::to_value(&request).unwrap();
        mixed["command"]["comment_id"] = serde_json::json!(Uuid::new_v4());
        assert!(decode(scope, &mixed.to_string()).is_err());
        let mut invalid = serde_json::to_value(&request).unwrap();
        invalid["command"]["expected_revision"] = serde_json::json!(0);
        assert!(decode(scope, &invalid.to_string()).is_err());
        assert!(decode(ModerationScope { actor_id: Uuid::new_v4(), ..scope }, &raw).is_err());
    }
}
