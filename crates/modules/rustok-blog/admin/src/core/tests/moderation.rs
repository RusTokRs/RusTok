use crate::core::creation::{CreationScope, JournalError};
use crate::core::{ModerationRequest, moderation_page_view};
use crate::core::{decode_moderation, encode_moderation};
use crate::model::BlogModerationStatus;
use uuid::Uuid;

#[test]
fn moderation_pagination_bounds_empty_zero_and_extreme_owner_values() {
    let empty = moderation_page_view(0, 0, 0);
    assert_eq!(empty.current_page, 1);
    assert_eq!(empty.total_pages, 1);
    assert!(!empty.can_previous && !empty.can_next);
    let last = moderation_page_view(u64::MAX, 1, u64::MAX);
    assert_eq!(last.current_page, u64::MAX);
    assert_eq!(last.total_pages, u64::MAX);
    assert!(last.can_previous && !last.can_next);
    let second = moderation_page_view(2, 20, 21);
    assert_eq!(second.current_page, 2);
    assert_eq!(second.total_pages, 2);
    assert!(second.can_previous && !second.can_next);
}

#[test]
fn moderation_request_ownership_is_unique_even_for_the_same_comment() {
    let previous = ModerationRequest::new(
        Some("post-1".into()),
        "comment-1".into(),
        "42".into(),
        BlogModerationStatus::Spam,
        Some("en".into()),
    );
    let current = ModerationRequest::new(
        Some("post-1".into()),
        "comment-1".into(),
        "42".into(),
        BlogModerationStatus::Spam,
        Some("en".into()),
    );

    assert!(!previous.is_current(Some(&current)));
    assert!(current.is_current(Some(&current)));
    assert_ne!(previous.command_id(), current.command_id());
    assert!(ModerationRequest::can_start(None));
    assert!(!ModerationRequest::can_start(Some(&current)));
    assert!(current.matches_comment("comment-1"));
    assert!(!current.matches_comment("comment-2"));
}

#[test]
fn retired_moderation_completion_cannot_acknowledge_a_reopened_attempt() {
    let request = ModerationRequest::new(
        Some("post-1".into()),
        "comment-1".into(),
        "42".into(),
        BlogModerationStatus::Spam,
        Some("en".into()),
    );
    let first_epoch = Uuid::new_v4();
    let reopened_epoch = Uuid::new_v4();
    let reopened = request.clone();
    assert!(!request.is_current_attempt(first_epoch, None, Some(&reopened)));
    assert!(!request.is_current_attempt(first_epoch, Some(reopened_epoch), Some(&reopened)));
    assert!(!request.is_current_attempt(reopened_epoch, Some(reopened_epoch), None));
    assert!(request.is_current_attempt(reopened_epoch, Some(reopened_epoch), Some(&reopened)));
}

#[test]
fn moderation_result_is_scoped_to_the_post_that_started_it() {
    let request = ModerationRequest::new(
        Some("post-1".into()),
        "comment-1".into(),
        "42".into(),
        BlogModerationStatus::Spam,
        Some("en".into()),
    );

    assert!(request.targets_post(Some("post-1")));
    assert!(!request.targets_post(Some("post-2")));
    assert!(!request.targets_post(None));
}

#[test]
fn moderation_journal_retains_decision_and_rejects_scope_substitution() {
    let scope = CreationScope {
        actor_id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4(),
    };
    let post = Uuid::new_v4().to_string();
    let request = ModerationRequest::new(
        Some(post.clone()),
        Uuid::new_v4().to_string(),
        "42".into(),
        BlogModerationStatus::Trash,
        Some("fr".into()),
    );
    let raw = encode_moderation(scope, &request).unwrap();
    let replay = decode_moderation(scope, &post, &raw).unwrap();
    assert_eq!(replay, request);
    assert_eq!(replay.status(), BlogModerationStatus::Trash);
    assert_eq!(replay.expected_revision(), "42");
    assert_eq!(replay.locale().as_deref(), Some("fr"));
    assert_eq!(
        decode_moderation(
            CreationScope {
                actor_id: Uuid::new_v4(),
                ..scope
            },
            &post,
            &raw
        ),
        Err(JournalError::Changed)
    );
    assert_eq!(
        decode_moderation(scope, &Uuid::new_v4().to_string(), &raw),
        Err(JournalError::Changed)
    );
    assert_eq!(
        decode_moderation(scope, &post, "{}"),
        Err(JournalError::Invalid)
    );
}

#[test]
fn queue_provenance_rejects_other_principals_posts_pages_and_generations() {
    use crate::core::{EditorPrincipal, ModerationQueueKey};
    let owner = EditorPrincipal {
        actor_id: Some(Uuid::new_v4().to_string()),
        tenant: Some("tenant-a".into()),
    };
    let post = Some(Uuid::new_v4().to_string());
    let key = ModerationQueueKey::new(post.clone(), owner.clone(), 3, 4);
    assert_eq!(key.corrected_page(20, 21), 2);
    assert_eq!(key.corrected_page(20, 0), 1);
    assert_ne!(
        key,
        ModerationQueueKey::new(post.clone(), owner.clone(), 2, 4)
    );
    assert_ne!(
        key,
        ModerationQueueKey::new(post.clone(), owner.clone(), 3, 5)
    );
    assert_ne!(
        key,
        ModerationQueueKey::new(Some(Uuid::new_v4().to_string()), owner.clone(), 3, 4)
    );
    assert_ne!(
        key,
        ModerationQueueKey::new(
            post,
            EditorPrincipal {
                tenant: Some("tenant-b".into()),
                ..owner
            },
            3,
            4
        )
    );
}
