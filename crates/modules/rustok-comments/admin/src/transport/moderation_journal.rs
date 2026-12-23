use crate::core::{ModerationScope, RetainedModeration};

use rustok_ui_leptos::retained_journal::{self as persistent, JournalError};

fn key(scope: ModerationScope) -> String {
    format!(
        "rustok:comments:moderation:leptos:v1:{}:{}",
        scope.tenant_id, scope.actor_id
    )
}

fn decode(scope: ModerationScope, raw: &str) -> Result<RetainedModeration, JournalError> {
    let request: RetainedModeration =
        serde_json::from_str(raw).map_err(|_| JournalError::Invalid)?;
    if !request.valid_for(scope) {
        return Err(JournalError::Invalid);
    }
    Ok(request)
}

pub(crate) async fn load(
    scope: ModerationScope,
) -> Result<Option<RetainedModeration>, JournalError> {
    persistent::load(&key(scope), |raw| decode(scope, raw)).await
}

pub(crate) async fn retain(request: &RetainedModeration, retry: bool) -> Result<(), JournalError> {
    let scope = request.scope;
    if !request.valid_for(scope) {
        return Err(JournalError::Invalid);
    }
    let raw = serde_json::to_string(request).map_err(|_| JournalError::Invalid)?;
    persistent::retain(&key(scope), request, &raw, retry, |raw| decode(scope, raw)).await
}

pub(crate) async fn clear(request: &RetainedModeration) -> Result<(), JournalError> {
    persistent::clear(&key(request.scope), request, |raw| {
        decode(request.scope, raw)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        ModerationCommand, ModerationSession, SetCommentStatusCommand, SetThreadStatusCommand,
    };
    use rustok_comments_ports::{CommentStatus, CommentThreadStatus};
    use uuid::Uuid;

    #[test]
    fn journal_roundtrip_binds_actor_tenant_revision_and_locale() {
        let scope = ModerationScope {
            tenant_id: Uuid::new_v4(),
            actor_id: Uuid::new_v4(),
        };
        let request = RetainedModeration::new(
            ModerationSession {
                scope,
                fallback_locale: "en".into(),
            },
            SetCommentStatusCommand::new(
                Uuid::new_v4().to_string(),
                i64::MAX,
                CommentStatus::Spam,
                "ru".into(),
            ),
        );
        let raw = serde_json::to_string(&request).unwrap();
        assert_eq!(decode(scope, &raw).unwrap(), request);
        assert!(
            decode(
                ModerationScope {
                    actor_id: Uuid::new_v4(),
                    ..scope
                },
                &raw
            )
            .is_err()
        );
        assert!(
            decode(
                ModerationScope {
                    tenant_id: Uuid::new_v4(),
                    ..scope
                },
                &raw
            )
            .is_err()
        );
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
        assert_ne!(
            key(scope),
            key(ModerationScope {
                tenant_id: Uuid::new_v4(),
                ..scope
            })
        );
    }

    #[test]
    fn thread_decision_roundtrip_is_disjoint_from_comment_decisions() {
        let scope = ModerationScope {
            tenant_id: Uuid::new_v4(),
            actor_id: Uuid::new_v4(),
        };
        let request = RetainedModeration::new_thread(
            ModerationSession {
                scope,
                fallback_locale: "en".into(),
            },
            SetThreadStatusCommand::new(
                Uuid::new_v4().to_string(),
                CommentThreadStatus::Closed,
                i64::MAX,
            ),
        );
        let raw = serde_json::to_string(&request).unwrap();
        assert_eq!(decode(scope, &raw).unwrap(), request);
        let mut mixed = serde_json::to_value(&request).unwrap();
        mixed["command"]["comment_id"] = serde_json::json!(Uuid::new_v4());
        assert!(decode(scope, &mixed.to_string()).is_err());
        let mut invalid = serde_json::to_value(&request).unwrap();
        invalid["command"]["expected_revision"] = serde_json::json!(0);
        assert!(decode(scope, &invalid.to_string()).is_err());
        assert!(
            decode(
                ModerationScope {
                    actor_id: Uuid::new_v4(),
                    ..scope
                },
                &raw
            )
            .is_err()
        );
    }
}
