//! Framework-agnostic helpers for the comments admin UI.
//!
//! This layer owns request/view policy that can be reused by future host adapters
//! without depending on framework runtime types.

use std::fmt::{Display, Formatter};

use rustok_api::RichTextView;
use rustok_comments_ports::{
    CommentRecord, CommentStatus, CommentThreadDetail, CommentThreadStatus, CommentThreadSummary,
};
use rustok_ui_core::{AdminQueryKey, UiRouteQueryIntent, normalize_ui_text};
use uuid::Uuid;

pub(crate) const DEFAULT_PAGE_SIZE: u64 = 20;
pub(crate) const DEFAULT_DETAIL_PER_PAGE: u64 = 100;
pub(crate) const MAX_PAGE_SIZE: u64 = 100;

pub(crate) const COMMENTS_ADMIN_THREAD_QUERY_KEY: &str = AdminQueryKey::ThreadId.as_str();
pub(crate) const COMMENTS_ADMIN_LOCALE_QUERY_KEY: &str = AdminQueryKey::Locale.as_str();

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommentsAdminValidationError {
    EmptyThreadId,
    InvalidThreadId(String),
    NilThreadId,
    EmptyCommentId,
    InvalidCommentId(String),
    NilCommentId,
    InvalidRevision,
}

impl Display for CommentsAdminValidationError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyThreadId => write!(f, "thread_id must not be empty"),
            Self::InvalidThreadId(err) => write!(f, "invalid thread_id UUID: {err}"),
            Self::NilThreadId => write!(f, "thread_id must not be nil UUID"),
            Self::EmptyCommentId => write!(f, "comment_id must not be empty"),
            Self::InvalidCommentId(err) => write!(f, "invalid comment_id UUID: {err}"),
            Self::NilCommentId => write!(f, "comment_id must not be nil UUID"),
            Self::InvalidRevision => write!(f, "expected revision must be positive"),
        }
    }
}

impl std::error::Error for CommentsAdminValidationError {}

pub(crate) fn comments_admin_select_thread_query_intent(
    thread_id: &str,
) -> Option<UiRouteQueryIntent> {
    let thread_id = normalize_ui_text(thread_id)?;
    Some(UiRouteQueryIntent::push(
        COMMENTS_ADMIN_THREAD_QUERY_KEY,
        thread_id,
    ))
}

pub(crate) fn comments_admin_locale_query_intent(locale: &str) -> UiRouteQueryIntent {
    match normalize_ui_text(locale) {
        Some(locale) => UiRouteQueryIntent::replace(COMMENTS_ADMIN_LOCALE_QUERY_KEY, locale),
        None => UiRouteQueryIntent::clear(COMMENTS_ADMIN_LOCALE_QUERY_KEY),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommentThreadsRequest {
    pub page: u64,
    pub per_page: u64,
    pub target_type: String,
    pub thread_status: Option<CommentThreadStatus>,
    pub comment_status: Option<CommentStatus>,
}

impl CommentThreadsRequest {
    pub(crate) fn from_filters(
        page: u64,
        per_page: u64,
        target_type: String,
        thread_status_filter: &str,
        comment_status_filter: &str,
    ) -> Self {
        Self {
            page: page.max(1),
            per_page: per_page.clamp(1, MAX_PAGE_SIZE),
            target_type: target_type.trim().to_string(),
            thread_status: parse_thread_status(thread_status_filter),
            comment_status: parse_comment_status(comment_status_filter),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommentThreadDetailRequest {
    pub thread_id: String,
    pub locale: String,
    pub page: u64,
    pub per_page: u64,
}

impl CommentThreadDetailRequest {
    pub(crate) fn new(thread_id: String, locale: String, page: u64, per_page: u64) -> Self {
        Self {
            thread_id,
            locale: locale.trim().to_string(),
            page: page.max(1),
            per_page: per_page.clamp(1, MAX_PAGE_SIZE),
        }
    }

    pub(crate) fn validate(&self) -> Result<Uuid, CommentsAdminValidationError> {
        let trimmed = self.thread_id.trim();
        if trimmed.is_empty() {
            return Err(CommentsAdminValidationError::EmptyThreadId);
        }
        let parsed = Uuid::parse_str(trimmed)
            .map_err(|e| CommentsAdminValidationError::InvalidThreadId(e.to_string()))?;
        if parsed.is_nil() {
            return Err(CommentsAdminValidationError::NilThreadId);
        }
        Ok(parsed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetThreadStatusCommand {
    pub thread_id: String,
    pub status: CommentThreadStatus,
    pub expected_revision: i64,
}

impl SetThreadStatusCommand {
    pub(crate) fn new(
        thread_id: String,
        status: CommentThreadStatus,
        expected_revision: i64,
    ) -> Self {
        Self {
            thread_id,
            status,
            expected_revision,
        }
    }

    pub(crate) fn validate(&self) -> Result<Uuid, CommentsAdminValidationError> {
        let trimmed = self.thread_id.trim();
        if trimmed.is_empty() {
            return Err(CommentsAdminValidationError::EmptyThreadId);
        }
        let parsed = Uuid::parse_str(trimmed)
            .map_err(|e| CommentsAdminValidationError::InvalidThreadId(e.to_string()))?;
        if parsed.is_nil() {
            return Err(CommentsAdminValidationError::NilThreadId);
        }
        if self.expected_revision <= 0 {
            return Err(CommentsAdminValidationError::InvalidRevision);
        }
        Ok(parsed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetCommentStatusCommand {
    pub comment_id: String,
    pub expected_revision: i64,
    pub status: CommentStatus,
    pub locale: String,
}

impl SetCommentStatusCommand {
    pub(crate) fn new(
        comment_id: String,
        expected_revision: i64,
        status: CommentStatus,
        locale: String,
    ) -> Self {
        Self {
            comment_id,
            expected_revision,
            status,
            locale: locale.trim().to_string(),
        }
    }

    pub(crate) fn validate(&self) -> Result<Uuid, CommentsAdminValidationError> {
        let trimmed = self.comment_id.trim();
        if trimmed.is_empty() {
            return Err(CommentsAdminValidationError::EmptyCommentId);
        }
        let parsed = Uuid::parse_str(trimmed)
            .map_err(|e| CommentsAdminValidationError::InvalidCommentId(e.to_string()))?;
        if parsed.is_nil() {
            return Err(CommentsAdminValidationError::NilCommentId);
        }
        if self.expected_revision <= 0 {
            return Err(CommentsAdminValidationError::InvalidRevision);
        }
        Ok(parsed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModerationScope {
    #[serde(rename = "tenant_id")]
    pub binding: Uuid,
    pub actor_id: Uuid,
}

impl ModerationScope {
    pub(crate) fn matches_actor(self, actor: Option<&str>) -> bool {
        !self.binding.is_nil()
            && !self.actor_id.is_nil()
            && actor.and_then(|id| Uuid::parse_str(id).ok()) == Some(self.actor_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ModerationSession {
    pub scope: ModerationScope,
    pub fallback_locale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainedModeration {
    pub scope: ModerationScope,
    pub command_id: Uuid,
    pub command: ModerationCommand,
    pub fallback_locale: String,
}

// The command shapes are disjoint and deny unknown fields. The existing
// comment journal encoding remains the canonical comment variant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum ModerationCommand {
    Comment(SetCommentStatusCommand),
    Thread(SetThreadStatusCommand),
}

impl ModerationCommand {
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Comment(command) => {
                command.validate().is_ok() && !command.locale.trim().is_empty()
            }
            Self::Thread(command) => command.validate().is_ok(),
        }
    }

    pub(crate) fn busy_key(&self) -> String {
        match self {
            Self::Comment(command) => format_busy_key("comment", &command.comment_id),
            Self::Thread(command) => format_busy_key("thread", &command.thread_id),
        }
    }

    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Comment(command) => format!(
                "{} · {} · revision {}",
                command.comment_id,
                comment_status_label(command.status),
                command.expected_revision
            ),
            Self::Thread(command) => format!(
                "{} · {} · revision {}",
                command.thread_id,
                thread_status_label(command.status),
                command.expected_revision
            ),
        }
    }
}

pub(crate) enum ModerationDecision {
    Comment(DetailKey, String, i64, CommentStatus),
    Thread(CommentThreadStatus),
}

impl RetainedModeration {
    pub(crate) fn new(session: ModerationSession, command: SetCommentStatusCommand) -> Self {
        Self::from_command(session, ModerationCommand::Comment(command))
    }

    pub(crate) fn new_thread(session: ModerationSession, command: SetThreadStatusCommand) -> Self {
        Self::from_command(session, ModerationCommand::Thread(command))
    }

    fn from_command(session: ModerationSession, command: ModerationCommand) -> Self {
        Self {
            scope: session.scope,
            command_id: Uuid::new_v4(),
            command,
            fallback_locale: session.fallback_locale,
        }
    }

    pub(crate) fn valid_for(&self, scope: ModerationScope) -> bool {
        self.scope == scope
            && !scope.binding.is_nil()
            && !scope.actor_id.is_nil()
            && !self.command_id.is_nil()
            && self.command.valid()
            && !self.fallback_locale.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DetailKey {
    pub actor_id: Option<String>,
    pub tenant: Option<String>,
    pub thread_id: Option<String>,
    pub locale: String,
    pub generation: u64,
}

impl DetailKey {
    pub(crate) fn admits(
        &self,
        live: &Self,
        detail: &CommentThreadDetail,
        comment_id: &str,
        revision: i64,
    ) -> bool {
        self == live
            && revision > 0
            && self
                .thread_id
                .as_deref()
                .and_then(|id| Uuid::parse_str(id).ok())
                == Some(detail.thread.id)
            && detail
                .comments
                .iter()
                .any(|row| row.id.to_string() == comment_id && row.revision == Some(revision))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum ModerationOutcome {
    Applied,
    Rejected,
    StaleRevision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommentThreadListItemViewModel {
    pub id: String,
    pub target_label: String,
    pub status_label: &'static str,
    pub comment_count: i32,
}

impl CommentThreadListItemViewModel {
    pub(crate) fn from_summary(thread: &CommentThreadSummary) -> Self {
        Self {
            id: thread.id.to_string(),
            target_label: format_target_label(&thread.target_type, &thread.target_id.to_string()),
            status_label: thread_status_label(thread.status),
            comment_count: thread.comment_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommentThreadDetailViewModel {
    pub target_label: String,
    pub status: CommentThreadStatus,
    pub status_label: &'static str,
    pub comment_count: i32,
}

impl CommentThreadDetailViewModel {
    pub(crate) fn from_detail(detail: &CommentThreadDetail) -> Self {
        Self {
            target_label: format_target_label(
                &detail.thread.target_type,
                &detail.thread.target_id.to_string(),
            ),
            status: detail.thread.status,
            status_label: thread_status_label(detail.thread.status),
            comment_count: detail.thread.comment_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommentRowViewModel {
    pub id: String,
    pub revision: Option<i64>,
    pub author_id: String,
    pub created_at: String,
    pub body: RichTextView,
    pub status: CommentStatus,
    pub status_label: &'static str,
    pub requested_locale: String,
    pub effective_locale: String,
}

impl CommentRowViewModel {
    pub(crate) fn from_record(comment: &CommentRecord) -> Self {
        Self {
            id: comment.id.to_string(),
            revision: comment.revision,
            author_id: comment.author_id.to_string(),
            created_at: comment.created_at.clone(),
            body: comment.body.clone(),
            status: comment.status,
            status_label: comment_status_label(comment.status),
            requested_locale: comment.requested_locale.clone(),
            effective_locale: comment.effective_locale.clone(),
        }
    }
}

pub(crate) fn parse_thread_status(value: &str) -> Option<CommentThreadStatus> {
    match value.trim() {
        "open" => Some(CommentThreadStatus::Open),
        "closed" => Some(CommentThreadStatus::Closed),
        _ => None,
    }
}

pub(crate) fn parse_comment_status(value: &str) -> Option<CommentStatus> {
    match value.trim() {
        "pending" => Some(CommentStatus::Pending),
        "approved" => Some(CommentStatus::Approved),
        "spam" => Some(CommentStatus::Spam),
        "trash" => Some(CommentStatus::Trash),
        _ => None,
    }
}

pub(crate) fn thread_status_label(status: CommentThreadStatus) -> &'static str {
    match status {
        CommentThreadStatus::Open => "open",
        CommentThreadStatus::Closed => "closed",
    }
}

pub(crate) fn comment_status_label(status: CommentStatus) -> &'static str {
    match status {
        CommentStatus::Pending => "pending",
        CommentStatus::Approved => "approved",
        CommentStatus::Spam => "spam",
        CommentStatus::Trash => "trash",
    }
}

pub(crate) fn format_busy_key(entity: &str, id: &str) -> String {
    format!("{entity}:{id}")
}

fn format_target_label(target_type: &str, target_id: &str) -> String {
    format!("{}:{}", target_type.trim(), target_id.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn builds_thread_route_query_push_intent() {
        let intent = comments_admin_select_thread_query_intent(" thread-1 ").unwrap();

        assert_eq!(
            intent,
            UiRouteQueryIntent::Push {
                key: COMMENTS_ADMIN_THREAD_QUERY_KEY,
                value: "thread-1".to_string(),
            }
        );
        assert_eq!(
            intent.into_write(),
            rustok_ui_core::UiRouteQueryWrite {
                updates: vec![(
                    COMMENTS_ADMIN_THREAD_QUERY_KEY,
                    Some("thread-1".to_string())
                )],
                replace: false,
            }
        );
        assert_eq!(comments_admin_select_thread_query_intent("   "), None);
    }

    #[test]
    fn builds_locale_route_query_replace_or_clear_intent() {
        let intent = comments_admin_locale_query_intent(" ru ");
        assert_eq!(
            intent,
            UiRouteQueryIntent::Replace {
                key: COMMENTS_ADMIN_LOCALE_QUERY_KEY,
                value: "ru".to_string(),
            }
        );
        assert_eq!(
            intent.into_write(),
            rustok_ui_core::UiRouteQueryWrite {
                updates: vec![(COMMENTS_ADMIN_LOCALE_QUERY_KEY, Some("ru".to_string()))],
                replace: true,
            }
        );

        let intent = comments_admin_locale_query_intent("   ");
        assert_eq!(
            intent,
            UiRouteQueryIntent::Clear {
                key: COMMENTS_ADMIN_LOCALE_QUERY_KEY,
            }
        );
        assert_eq!(
            intent.into_write(),
            rustok_ui_core::UiRouteQueryWrite {
                updates: vec![(COMMENTS_ADMIN_LOCALE_QUERY_KEY, None)],
                replace: true,
            }
        );
    }

    #[test]
    fn parses_thread_status_filters() {
        assert_eq!(parse_thread_status("open"), Some(CommentThreadStatus::Open));
        assert_eq!(
            parse_thread_status("closed"),
            Some(CommentThreadStatus::Closed)
        );
        assert_eq!(parse_thread_status(" all "), None);
        assert_eq!(parse_thread_status(""), None);
    }

    #[test]
    fn parses_comment_status_filters() {
        assert_eq!(
            parse_comment_status("pending"),
            Some(CommentStatus::Pending)
        );
        assert_eq!(
            parse_comment_status("approved"),
            Some(CommentStatus::Approved)
        );
        assert_eq!(parse_comment_status("spam"), Some(CommentStatus::Spam));
        assert_eq!(parse_comment_status("trash"), Some(CommentStatus::Trash));
        assert_eq!(parse_comment_status("all"), None);
    }

    #[test]
    fn builds_thread_list_request_from_ui_filters() {
        let request = CommentThreadsRequest::from_filters(
            0,
            0,
            " blog_post ".to_string(),
            "closed",
            "approved",
        );

        assert_eq!(request.page, 1);
        assert_eq!(request.per_page, 1);
        assert_eq!(request.target_type, "blog_post");
        assert_eq!(request.thread_status, Some(CommentThreadStatus::Closed));
        assert_eq!(request.comment_status, Some(CommentStatus::Approved));
    }

    #[test]
    fn normalizes_detail_request_pagination_and_locale() {
        let request =
            CommentThreadDetailRequest::new("thread-1".to_string(), " ru ".to_string(), 0, 0);

        assert_eq!(request.thread_id, "thread-1");
        assert_eq!(request.locale, "ru");
        assert_eq!(request.page, 1);
        assert_eq!(request.per_page, 1);
    }

    #[test]
    fn normalizes_comment_status_command_locale() {
        let command = SetCommentStatusCommand::new(
            "comment-1".to_string(),
            1,
            CommentStatus::Spam,
            " en ".to_string(),
        );

        assert_eq!(command.comment_id, "comment-1");
        assert_eq!(command.status, CommentStatus::Spam);
        assert_eq!(command.locale, "en");
    }

    #[test]
    fn maps_thread_summary_to_list_view_model() {
        let target_id = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap();
        let thread = thread_summary(target_id, CommentThreadStatus::Closed, 7);

        let view_model = CommentThreadListItemViewModel::from_summary(&thread);

        assert_eq!(view_model.id, thread.id.to_string());
        assert_eq!(
            view_model.target_label,
            "blog_post:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
        );
        assert_eq!(view_model.status_label, "closed");
        assert_eq!(view_model.comment_count, 7);
    }

    #[test]
    fn maps_detail_summary_to_view_model() {
        let target_id = Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb").unwrap();
        let detail = CommentThreadDetail {
            thread: thread_summary(target_id, CommentThreadStatus::Open, 2),
            comments: vec![],
            total_comments: 2,
        };

        let view_model = CommentThreadDetailViewModel::from_detail(&detail);

        assert_eq!(
            view_model.target_label,
            "blog_post:bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
        );
        assert_eq!(view_model.status, CommentThreadStatus::Open);
        assert_eq!(view_model.status_label, "open");
        assert_eq!(view_model.comment_count, 2);
    }

    #[test]
    fn maps_comment_record_to_row_view_model() {
        let comment = comment_record();

        let view_model = CommentRowViewModel::from_record(&comment);

        assert_eq!(view_model.id, comment.id.to_string());
        assert_eq!(view_model.author_id, comment.author_id.to_string());
        assert_eq!(view_model.created_at, "2026-06-07T00:00:00Z");
        assert_eq!(view_model.body, comment.body);
        assert_eq!(view_model.status, CommentStatus::Pending);
        assert_eq!(view_model.status_label, "pending");
        assert_eq!(view_model.requested_locale, "ru");
        assert_eq!(view_model.effective_locale, "ru");
    }

    #[test]
    fn validates_thread_detail_request_and_rejects_nil_or_invalid_uuid() {
        let valid_id = Uuid::new_v4();
        let req = CommentThreadDetailRequest::new(valid_id.to_string(), "en".to_string(), 1, 20);
        assert_eq!(req.validate().unwrap(), valid_id);

        let empty = CommentThreadDetailRequest::new("   ".to_string(), "en".to_string(), 1, 20);
        assert_eq!(
            empty.validate().unwrap_err(),
            CommentsAdminValidationError::EmptyThreadId
        );

        let invalid =
            CommentThreadDetailRequest::new("not-a-uuid".to_string(), "en".to_string(), 1, 20);
        assert!(matches!(
            invalid.validate().unwrap_err(),
            CommentsAdminValidationError::InvalidThreadId(_)
        ));

        let nil = CommentThreadDetailRequest::new(Uuid::nil().to_string(), "en".to_string(), 1, 20);
        assert_eq!(
            nil.validate().unwrap_err(),
            CommentsAdminValidationError::NilThreadId
        );
    }

    #[test]
    fn validates_set_thread_status_command() {
        let valid_id = Uuid::new_v4();
        let cmd = SetThreadStatusCommand::new(valid_id.to_string(), CommentThreadStatus::Closed, 1);
        assert_eq!(cmd.validate().unwrap(), valid_id);
        let invalid_revision =
            SetThreadStatusCommand::new(valid_id.to_string(), CommentThreadStatus::Closed, 0);
        assert_eq!(
            invalid_revision.validate().unwrap_err(),
            CommentsAdminValidationError::InvalidRevision
        );

        let empty = SetThreadStatusCommand::new("".to_string(), CommentThreadStatus::Open, 1);
        assert_eq!(
            empty.validate().unwrap_err(),
            CommentsAdminValidationError::EmptyThreadId
        );

        let nil =
            SetThreadStatusCommand::new(Uuid::nil().to_string(), CommentThreadStatus::Open, 1);
        assert_eq!(
            nil.validate().unwrap_err(),
            CommentsAdminValidationError::NilThreadId
        );
    }

    #[test]
    fn validates_set_comment_status_command() {
        let valid_id = Uuid::new_v4();
        let cmd = SetCommentStatusCommand::new(
            valid_id.to_string(),
            1,
            CommentStatus::Approved,
            "en".to_string(),
        );
        assert_eq!(cmd.validate().unwrap(), valid_id);

        let empty = SetCommentStatusCommand::new(
            "  ".to_string(),
            1,
            CommentStatus::Approved,
            "en".to_string(),
        );
        assert_eq!(
            empty.validate().unwrap_err(),
            CommentsAdminValidationError::EmptyCommentId
        );

        let nil = SetCommentStatusCommand::new(
            Uuid::nil().to_string(),
            1,
            CommentStatus::Trash,
            "en".to_string(),
        );
        assert_eq!(
            nil.validate().unwrap_err(),
            CommentsAdminValidationError::NilCommentId
        );
    }

    #[test]
    fn verifies_busy_key_formatting() {
        assert_eq!(format_busy_key("thread", "123"), "thread:123");
    }

    #[test]
    fn detail_admission_rejects_stale_generation_thread_actor_and_revision() {
        let thread = thread_summary(Uuid::new_v4(), CommentThreadStatus::Open, 1);
        let row = comment_record();
        let id = row.id.to_string();
        let key = DetailKey {
            actor_id: Some(Uuid::new_v4().to_string()),
            tenant: Some("tenant".into()),
            thread_id: Some(thread.id.to_string()),
            locale: "ru".into(),
            generation: 4,
        };
        let detail = CommentThreadDetail {
            thread,
            comments: vec![row],
            total_comments: 1,
        };
        assert!(key.admits(&key, &detail, &id, 1));
        assert!(!key.admits(&key, &detail, &id, 2));
        for live in [
            DetailKey {
                generation: 5,
                ..key.clone()
            },
            DetailKey {
                actor_id: Some(Uuid::new_v4().to_string()),
                ..key.clone()
            },
            DetailKey {
                tenant: Some("other".into()),
                ..key.clone()
            },
            DetailKey {
                thread_id: Some(Uuid::new_v4().to_string()),
                ..key.clone()
            },
            DetailKey {
                locale: "en".into(),
                ..key.clone()
            },
        ] {
            assert!(!key.admits(&live, &detail, &id, 1));
        }
    }

    #[test]
    fn resolves_comment_status_labels() {
        assert_eq!(comment_status_label(CommentStatus::Pending), "pending");
        assert_eq!(comment_status_label(CommentStatus::Approved), "approved");
        assert_eq!(comment_status_label(CommentStatus::Spam), "spam");
        assert_eq!(comment_status_label(CommentStatus::Trash), "trash");
    }

    #[test]
    fn formats_validation_errors() {
        assert_eq!(
            CommentsAdminValidationError::EmptyThreadId.to_string(),
            "thread_id must not be empty"
        );
        assert_eq!(
            CommentsAdminValidationError::NilThreadId.to_string(),
            "thread_id must not be nil UUID"
        );
        assert_eq!(
            CommentsAdminValidationError::EmptyCommentId.to_string(),
            "comment_id must not be empty"
        );
        assert_eq!(
            CommentsAdminValidationError::NilCommentId.to_string(),
            "comment_id must not be nil UUID"
        );
    }

    fn thread_summary(
        target_id: Uuid,
        status: CommentThreadStatus,
        comment_count: i32,
    ) -> CommentThreadSummary {
        CommentThreadSummary {
            id: Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
            binding: Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap(),
            target_type: "blog_post".to_string(),
            target_id,
            status,
            status_revision: 1,
            comment_count,
            last_commented_at: Some("2026-06-07T00:00:00Z".to_string()),
            created_at: "2026-06-07T00:00:00Z".to_string(),
            updated_at: "2026-06-07T00:00:00Z".to_string(),
        }
    }

    fn comment_record() -> CommentRecord {
        let document = serde_json::from_value(serde_json::json!({
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{"type": "text", "text": "Moderation body"}]
            }]
        }))
        .expect("test richtext");
        CommentRecord {
            id: Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap(),
            revision: Some(1),
            thread_id: Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
            target_type: "blog_post".to_string(),
            target_id: Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap(),
            requested_locale: "ru".to_string(),
            effective_locale: "ru".to_string(),
            author_id: Uuid::parse_str("44444444-4444-4444-4444-444444444444").unwrap(),
            parent_comment_id: None,
            body: rustok_api::RichTextView {
                document,
                html: "<p class=\"richtext-paragraph\">Moderation body</p>".to_string(),
            },
            body_text: "Moderation body".to_string(),
            status: CommentStatus::Pending,
            position: 1,
            created_at: "2026-06-07T00:00:00Z".to_string(),
            updated_at: "2026-06-07T00:00:00Z".to_string(),
        }
    }
}
