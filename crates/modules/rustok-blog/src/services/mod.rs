//! Services for the Blog module

mod analytics;
mod category;
mod comment;
mod comment_projection;
pub mod orchestration;
pub(crate) mod post;
pub(crate) mod preview_token;
mod rbac;
#[cfg(feature = "runtime")]
pub(crate) mod scheduler;
pub mod search_projection;
pub(crate) mod tag;
pub mod taxonomy;
mod widget;

pub use analytics::{BlogPostStatsSnapshot, load_blog_post_stats_snapshot};
pub use widget::BlogWidgetService;

pub use category::{CategoryCommandService, CategoryService};
pub use comment::CommentService;
pub use comment_projection::{
    BlogCommentCountReconciliationChange, BlogCommentCountReconciliationReport,
    BlogCommentProjectionHandler, MAX_COMMENT_COUNT_RECONCILIATION_BATCH,
};
pub use orchestration::*;
pub(crate) use post::BLOG_POST_TARGET_TYPE;
pub(crate) use post::MAX_POST_ARTICLE_BYTES;
pub use post::{
    BLOG_ROUTE_PREFIX, BlogPostRedirect, BlogPostRouteOwner, CANONICAL_POST_ROUTE_LOCALE,
    PostService, ScheduledPublishAdmission, ScheduledPublishCursor, ScheduledPublishReport,
    SharedScheduledPublishAdmission, canonical_post_route,
};
#[cfg(any(feature = "runtime", test))]
pub(crate) use post::{MAX_SCHEDULED_PUBLISH_BATCH, status_to_storage};
pub(crate) use post::{is_post_visible_for_channel, load_post_subject_snapshot};
pub use preview_token::{MAX_PREVIEW_TOKEN_CLEANUP_BATCH, PreviewToken, PreviewTokenService};
pub(crate) use rbac::can_read_non_public_posts;
pub use tag::{TagService, remove_post_tag_links_in_tx, replace_post_tag_links_in_tx};

#[cfg(test)]
mod orchestration_tests;
#[cfg(test)]
mod tag_tenant_integrity_tests;
