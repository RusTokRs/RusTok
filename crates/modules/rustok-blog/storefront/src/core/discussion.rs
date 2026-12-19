//! Framework-independent discussion ordering and exact producer identity.
#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
use crate::model::BlogDiscussionProps;
use crate::model::{BlogCommentList, BlogCommentListItem, BlogCommentsAvailability};
#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
use rustok_reactions_storefront::ReactionSubjectUiRef;
#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
use std::collections::VecDeque;
use std::collections::{HashMap, HashSet};

#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
pub fn reaction_subject(props: &BlogDiscussionProps) -> Result<ReactionSubjectUiRef, String> {
    ReactionSubjectUiRef::new(
        "blog",
        "post",
        props
            .post_id
            .parse::<uuid::Uuid>()
            .map_err(|_| "Invalid Blog post identity")?,
        props.version.to_string(),
    )
}

/// Parent-first stable ordering, bounded indentation and cycle-safe orphan handling.
pub fn order_comments(items: Vec<BlogCommentListItem>) -> Vec<(BlogCommentListItem, usize)> {
    let known: HashSet<_> = items.iter().map(|item| item.id.clone()).collect();
    let mut children: HashMap<Option<String>, Vec<BlogCommentListItem>> = HashMap::new();
    for item in &items {
        let parent = item
            .parent_comment_id
            .as_ref()
            .filter(|id| known.contains(*id) && *id != &item.id)
            .cloned();
        children.entry(parent).or_default().push(item.clone());
    }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut pending = children
        .get(&None)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|item| (item, 0usize))
        .collect::<Vec<_>>();
    let mut remaining = items.into_iter();
    while let Some((item, depth)) = pending.pop().or_else(|| {
        remaining
            .find(|item| !seen.contains(&item.id))
            .map(|item| (item, 0))
    }) {
        if !seen.insert(item.id.clone()) {
            continue;
        }
        if let Some(replies) = children.get(&Some(item.id.clone())) {
            pending.extend(
                replies
                    .iter()
                    .rev()
                    .cloned()
                    .map(|item| (item, depth.saturating_add(1))),
            );
        }
        result.push((item, depth.min(3)));
    }
    result
}

#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
const MAX_RETAINED_COMMENT_SUBMISSIONS: usize = 32;

/// Keeps one idempotency identity per exact Blog comment command payload.
///
/// A timeout is ambiguous: Comments may have committed before Blog's caller
/// deadline expired. Re-submitting the same payload must therefore reuse the
/// same command id, even if the user edits and then restores the draft.
#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentSubmissionIdentity {
    attempts: VecDeque<(String, String)>,
}

#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
impl CommentSubmissionIdentity {
    pub fn command_id_for(
        &mut self,
        actor_scope: (&str, &str),
        post_id: &str,
        locale: &str,
        parent_comment_id: Option<&str>,
        content: &rustok_api::RichTextDocument,
    ) -> Result<String, String> {
        let fingerprint =
            serde_json::to_string(&(actor_scope, post_id, locale, parent_comment_id, content))
                .map_err(|_| "Could not identify the comment submission payload".to_string())?;
        if let Some((_, command_id)) = self
            .attempts
            .iter()
            .find(|(existing, _)| existing == &fingerprint)
        {
            return Ok(command_id.clone());
        }

        // Never evict a command whose outcome may already have committed.
        if self.attempts.len() >= MAX_RETAINED_COMMENT_SUBMISSIONS {
            return Err("Comment submission journal is full".to_string());
        }
        let command_id = rustok_api::new_command_id();
        self.attempts.push_back((fingerprint, command_id.clone()));
        Ok(command_id)
    }

    /// A receipt resolves only its own command, not other ambiguous writes.
    pub fn acknowledge(&mut self, command_id: &str) {
        self.attempts.retain(|(_, id)| id != command_id);
    }
}

pub fn comment_indent(depth: usize) -> &'static str {
    ["ml-0", "ml-4", "ml-8", "ml-12"][depth.min(3)]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn comment(id: &str, parent: Option<&str>) -> BlogCommentListItem {
        BlogCommentListItem {
            id: id.into(),
            parent_comment_id: parent.map(str::to_owned),
            effective_locale: "en".into(),
            author_id: None,
            content_preview: id.into(),
            created_at: "2026-11-05T00:00:00Z".into(),
        }
    }
    #[test]
    fn discussion_keeps_orphans_cycles_and_deep_threads_visible_once() {
        let ordered = order_comments(vec![
            comment("child", Some("parent")),
            comment("parent", None),
            comment("orphan", Some("missing")),
            comment("a", Some("b")),
            comment("b", Some("a")),
        ]);
        assert_eq!(
            ordered
                .iter()
                .map(|(item, depth)| (item.id.as_str(), *depth))
                .collect::<Vec<_>>(),
            [
                ("parent", 0),
                ("child", 1),
                ("orphan", 0),
                ("a", 0),
                ("b", 1)
            ]
        );
        let mut deep = vec![comment("0", None)];
        for index in 1..10000 {
            deep.push(comment(&index.to_string(), Some(&(index - 1).to_string())));
        }
        let ordered = order_comments(deep);
        assert_eq!(ordered.len(), 10000);
        assert_eq!(ordered.last().unwrap().1, 3);
    }
    #[test]
    fn reaction_identity_never_guesses_an_owner_revision() {
        let mut props = BlogDiscussionProps {
            post_id: uuid::Uuid::new_v4().to_string(),
            version: 42,
            content_locale: "ru".into(),
            ui_locale: Some("fr".into()),
            comments: crate::model::BlogCommentList {
                availability: crate::model::BlogCommentsAvailability::Available,
                cached_snapshot: false,
                items: vec![],
                total: 0,
            },
            comments_page: 1,
        };
        assert_eq!(reaction_subject(&props).unwrap().subject_revision, "42");
        props.version = 0;
        assert!(reaction_subject(&props).is_err());
        props.version = 42;
        props.post_id = uuid::Uuid::nil().to_string();
        assert!(reaction_subject(&props).is_err());
    }
}

#[cfg(any(test, feature = "comment-island", not(feature = "ssr")))]
pub fn prepare_comment(
    post_id: &str,
    locale: &str,
    parent: Option<String>,
    command_id: String,
    content: rustok_api::RichTextDocument,
) -> crate::model::BlogCommentCreateRequest {
    let mut request = crate::model::BlogCommentCreateRequest::for_post_with_command_id(
        post_id.to_string(),
        locale.to_string(),
        command_id,
        content,
    );
    request.parent_comment_id = parent;
    request
}

/// Availability and paging decisions belong to the pure owner policy. Cached
/// snapshots are never rendered during an outage, and only AVAILABLE permits
/// reply commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentsView {
    pub show_section: bool,
    pub show_comments: bool,
    pub can_reply: bool,
    pub degraded_message: Option<(&'static str, &'static str)>,
    pub page: u64,
    pub total_pages: u64,
    pub previous_page: u64,
    pub next_page: u64,
    pub can_previous: bool,
    pub can_next: bool,
}

pub fn comments_view(comments: &BlogCommentList, requested_page: u64) -> CommentsView {
    use BlogCommentsAvailability::*;
    let degraded_message = match comments.availability {
        Available | Disabled => None,
        ReadOnly => Some((
            "blog.comments.readOnly",
            "Comments are closed for new replies.",
        )),
        Unavailable => Some((
            "blog.comments.unavailable",
            "Comments are temporarily unavailable. The article is still available.",
        )),
        Timeout => Some((
            "blog.comments.timeout",
            "Comments took too long to load. The article is still available.",
        )),
    };
    let total_pages = super::comments_pagination::comments_total_pages(comments.total);
    // Keep the page actually fetched, not an imaginary last page. If the
    // thread shrank, Previous takes the reader directly to its last valid page.
    let page = if comments.total == 0 {
        1
    } else {
        super::comments_pagination::bounded_comments_request_page(requested_page)
    };
    CommentsView {
        show_section: comments.availability != Disabled,
        show_comments: matches!(comments.availability, Available | ReadOnly),
        can_reply: comments.availability == Available,
        degraded_message,
        page,
        total_pages,
        previous_page: page.saturating_sub(1).clamp(1, total_pages),
        next_page: page.saturating_add(1).min(total_pages),
        can_previous: page > 1,
        can_next: page < total_pages,
    }
}

#[cfg(test)]
mod availability_tests {
    use super::*;

    #[test]
    fn outages_never_render_cached_comments_or_enable_writes() {
        for availability in [
            BlogCommentsAvailability::Unavailable,
            BlogCommentsAvailability::Timeout,
        ] {
            for cached_snapshot in [false, true] {
                let view = comments_view(
                    &BlogCommentList {
                        availability,
                        cached_snapshot,
                        items: vec![],
                        total: 0,
                    },
                    u64::MAX,
                );
                assert!(!view.can_reply);
                assert!(!view.show_comments);
                assert!(view.degraded_message.is_some());
                assert_eq!((view.page, view.previous_page, view.next_page), (1, 1, 1));
            }
        }
        let disabled = comments_view(
            &BlogCommentList {
                availability: BlogCommentsAvailability::Disabled,
                ..Default::default()
            },
            1,
        );
        assert!(!disabled.show_section);
        assert!(!disabled.show_comments);
        assert!(!disabled.can_reply);
        let read_only = comments_view(
            &BlogCommentList {
                availability: BlogCommentsAvailability::ReadOnly,
                ..Default::default()
            },
            1,
        );
        assert!(read_only.show_comments);
        assert!(!read_only.can_reply);
        let default = comments_view(&BlogCommentList::default(), 1);
        assert!(!default.show_comments);
        assert!(!default.can_reply);
        assert_eq!(
            default.degraded_message.map(|message| message.0),
            Some("blog.comments.unavailable")
        );
        let available = comments_view(
            &BlogCommentList {
                availability: BlogCommentsAvailability::Available,
                ..Default::default()
            },
            1,
        );
        assert!(available.show_comments);
        assert!(available.can_reply);
    }

    #[test]
    fn comment_navigation_recovers_from_a_shrunken_thread_and_stops_at_the_cap() {
        let mut comments = BlogCommentList {
            availability: BlogCommentsAvailability::Available,
            total: 21,
            ..Default::default()
        };
        let view = comments_view(&comments, 9);
        assert_eq!((view.page, view.total_pages, view.previous_page), (9, 2, 2));
        assert!(view.can_previous);
        assert!(!view.can_next);
        comments.total = 1;
        let view = comments_view(&comments, 2);
        assert_eq!((view.page, view.previous_page), (2, 1));
        assert!(view.can_previous);
        comments.total = u64::MAX;
        let cap = super::super::comments_pagination::MAX_COMMENTS_PAGE;
        let view = comments_view(&comments, cap);
        assert_eq!(
            (view.page, view.total_pages, view.next_page),
            (cap, cap, cap)
        );
        assert!(!view.can_next);
    }

    #[test]
    fn comment_submission_identity_reuses_payload_ids_until_owner_acknowledgement() {
        let mut identity = CommentSubmissionIdentity::default();
        let first_content = rustok_api::RichTextDocument::single_paragraph("Reply");
        let edited_content = rustok_api::RichTextDocument::single_paragraph("Edited reply");

        let first = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("parent"),
                &first_content,
            )
            .expect("the first command identity should be allocated");
        let retry = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("parent"),
                &first_content,
            )
            .expect("the retry should reuse its command identity");
        assert_eq!(retry, first);

        let edited = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("parent"),
                &edited_content,
            )
            .expect("an edited payload gets a separate command identity");
        assert_ne!(edited, first);

        let restored = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("parent"),
                &first_content,
            )
            .expect("restoring a previous payload reuses its original identity");
        assert_eq!(restored, first);

        let other_parent = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("other-parent"),
                &first_content,
            )
            .expect("a different reply target gets a separate identity");
        assert_ne!(other_parent, first);

        identity.acknowledge(&first);
        assert_eq!(
            identity
                .command_id_for(
                    ("shop", "actor"),
                    "post",
                    "fr-CA",
                    Some("parent"),
                    &edited_content
                )
                .unwrap(),
            edited
        );
        assert_eq!(
            identity
                .command_id_for(
                    ("shop", "actor"),
                    "post",
                    "fr-CA",
                    Some("other-parent"),
                    &first_content
                )
                .unwrap(),
            other_parent
        );
        assert_ne!(
            identity
                .command_id_for(
                    ("shop", "other-actor"),
                    "post",
                    "fr-CA",
                    Some("parent"),
                    &first_content
                )
                .unwrap(),
            first
        );
        let after_success = identity
            .command_id_for(
                ("shop", "actor"),
                "post",
                "fr-CA",
                Some("parent"),
                &first_content,
            )
            .expect("a later intentional submission gets a fresh identity");
        assert_ne!(after_success, first);
    }

    #[test]
    fn a_full_submission_journal_retains_every_unconfirmed_identity() {
        let mut identity = CommentSubmissionIdentity::default();
        let scope = ("shop", "actor");
        let first_content = rustok_api::RichTextDocument::single_paragraph("First");
        let first = identity
            .command_id_for(scope, "post", "en", None, &first_content)
            .unwrap();
        for index in 1..MAX_RETAINED_COMMENT_SUBMISSIONS {
            let text = format!("Reply {index}");
            let content = rustok_api::RichTextDocument::single_paragraph(text.as_str());
            identity
                .command_id_for(scope, "post", "en", None, &content)
                .unwrap();
        }
        let new_content = rustok_api::RichTextDocument::single_paragraph("New");
        assert!(
            identity
                .command_id_for(scope, "post", "en", None, &new_content)
                .is_err()
        );
        assert_eq!(
            identity
                .command_id_for(scope, "post", "en", None, &first_content)
                .unwrap(),
            first
        );
        identity.acknowledge(&first);
        assert!(
            identity
                .command_id_for(scope, "post", "en", None, &new_content)
                .is_ok()
        );
    }

    #[test]
    fn reply_command_keeps_the_exact_post_content_locale_and_parent() {
        let content = rustok_api::RichTextDocument::single_paragraph("Reply");
        let command_id = uuid::Uuid::new_v4().to_string();
        let request = prepare_comment(
            "post",
            "fr-CA",
            Some("parent".into()),
            command_id.clone(),
            content,
        );
        assert_eq!(request.command_id, command_id);
        assert_eq!(request.post_id, "post");
        assert_eq!(request.locale, "fr-CA");
        assert_eq!(request.parent_comment_id.as_deref(), Some("parent"));
    }
}
