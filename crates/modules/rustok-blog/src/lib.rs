//! # RusToK Blog
//!
//! Blog domain module for the RusToK platform.
//!
//! The crate owns Blog posts, Blog-specific Category membership/settings and tag
//! attachment state, while integrating with canonical platform owners through
//! explicit contracts. Physical source placement follows the canonical native
//! module layout; public compatibility is preserved through deliberate re-exports.

#[cfg(feature = "server")]
pub(crate) mod domain;
#[cfg(feature = "server")]
mod integrations;
#[cfg(feature = "server")]
pub mod module;

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;

#[cfg(feature = "server")]
pub use domain::normalization;
#[cfg(feature = "server")]
pub use domain::normalization::normalize_term_route_key;
#[cfg(feature = "server")]
pub use services::{BlogPostStatsSnapshot, load_blog_post_stats_snapshot};

#[cfg(feature = "server")]
pub use services::search_projection;
#[cfg(feature = "server")]
pub use services::search_projection::{
    BlogSearchProjectionSource, BlogSearchProjectionSourceFactory,
};

#[cfg(feature = "server")]
pub use controllers::openapi;
#[cfg(feature = "server")]
pub use domain::{richtext, state_machine};
#[cfg(feature = "server")]
pub use dto::{
    ArchivePostInput, BlogCategoryDirectoryEntry, BlogTagDirectoryEntry, BulkOperationFailure,
    BulkOperationResult, CategoryListItem, CategoryListResponse, CategoryResponse, CommentListItem,
    CommentResponse, CreateCategoryInput, CreateCommentInput, CreatePostInput, CreateTagInput,
    ListCategoriesFilter, ListCommentsFilter, ListTagsFilter, ModerateCommentInput,
    ModerateCommentStatus, PostListQuery, PostListResponse, PostResponse, PostSortField,
    PostSortOrder, PostSummary, PublicEditorialFeed, PublicFeaturedSelection,
    PublicLatestSelection, PublicPostPage, PublicPostsPageQuery, PublishedPostCursor, TagListItem,
    TagResponse, UpdateCategoryInput, UpdateCommentInput, UpdatePostInput, UpdateTagInput,
};
#[cfg(feature = "server")]
pub use dto::{
    BlogWidgetCatalog, BlogWidgetInput, BlogWidgetIssue, BlogWidgetPayload, BlogWidgetPreview,
    BlogWidgetSchema, BlogWidgetValidation,
};
#[cfg(feature = "server")]
pub use error::{BlogError, BlogPublicError, BlogResult};
#[cfg(feature = "server")]
pub use graphql::{BlogMutation, BlogQuery};
#[cfg(feature = "server")]
pub use integrations::channel_availability::{
    BlogChannelAvailability, BlogChannelRuntime, blog_module_available_from_host,
};
#[cfg(feature = "server")]
pub use integrations::editorial_authors::read_public_editorial_authors;
#[cfg(feature = "server")]
pub use integrations::public_comments_snapshot;
#[cfg(feature = "server")]
pub use integrations::public_comments_snapshot::{
    PublicCommentsAvailability, PublicCommentsRead, PublicCommentsSnapshotStore,
    list_public_comments_with_snapshot,
};
#[cfg(feature = "server")]
pub use integrations::reaction_subject::{
    BLOG_POST_REACTION_KIND, BLOG_REACTION_SOURCE, BLOG_REACTION_V1_KEY,
    BlogReactionSubjectProviderFactory,
};
#[cfg(feature = "server")]
pub use module::BlogModule;
#[cfg(feature = "server")]
pub use ports::BlogCategoryDeleteCleanupPort as TaxonomyCategoryDeleteCleanupPort;
#[cfg(feature = "server")]
pub use ports::published_post_read_context;
#[cfg(feature = "server")]
pub use ports::taxonomy::blog_taxonomy_from_runtime;
#[cfg(feature = "server")]
pub use ports::{
    BlogCategoryDeleteCleanupPort, BlogTaxonomyConnection, BlogTaxonomyPort,
    NoopBlogCategoryDeleteCleanupPort, NoopBlogTaxonomyPort,
};
#[cfg(feature = "server")]
pub use ports::{
    CreatePromotedPostInput, DemotedPostRecord, DemotedPostTranslationRecord,
    PromotedPostTranslationInput, create_promoted_post_in_tx, delete_demoted_post_in_tx,
    ensure_blog_category_exists_in_tx, ensure_blog_slug_unique_in_tx, load_post_for_demotion_in_tx,
    load_post_tag_ids_in_tx,
};
#[cfg(feature = "server")]
pub use rustok_api::StorageScope;
#[cfg(feature = "server")]
pub use rustok_comments_ports::CommentsThreadPort;
#[cfg(feature = "server")]
pub use services::BlogWidgetService;
#[cfg(feature = "server")]
pub use services::{
    BLOG_ROUTE_PREFIX, BlogPostRedirect, BlogPostRouteOwner, CANONICAL_POST_ROUTE_LOCALE,
    CategoryService, CommentService, PostService, PreviewToken, PreviewTokenService,
    ScheduledPublishCursor, ScheduledPublishReport, TagService, canonical_post_route,
    remove_post_tag_links_in_tx, replace_post_tag_links_in_tx,
};
#[cfg(feature = "server")]
pub use state_machine::BlogPostStatus;

#[cfg(all(test, feature = "server"))]
#[path = "../tests/support/schema.rs"]
mod test_schema;

#[cfg(all(test, feature = "server"))]
mod tests;
