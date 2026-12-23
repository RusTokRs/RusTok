//! # RusToK Forum Storefront
//!
//! Leptos storefront UI package for the `rustok-forum` module.
//! Provides forum discussion feeds, topic and reply views, and canonical route resolution.

#![recursion_limit = "512"]

pub mod core;
mod i18n;
mod model;
mod transport;
pub mod ui;

pub use model::{
    ForumTopicFeedOrder, ForumTopicSelection, StorefrontForumCategoryRouteDescriptor,
    StorefrontForumCategoryRouteDisposition, StorefrontForumCategoryRouteResolution,
    StorefrontForumQuoteContent, StorefrontForumQuoteTargetKind,
    StorefrontForumTopicRouteDescriptor, StorefrontForumTopicRouteDisposition,
    StorefrontForumTopicRouteResolution,
};
#[cfg(feature = "ssr")]
pub use transport::forum_reactions_enabled_for_tenant;
pub use transport::{
    StorefrontForumBulkReadResult, TransportError, fetch_storefront_forum,
    fetch_storefront_quote_content, fetch_storefront_quote_content_owner,
    fetch_storefront_reply_current_revision, fetch_storefront_topic_current_revision,
    mark_all_storefront_topics_read, mark_storefront_category_read, mark_storefront_topic_read,
    resolve_storefront_category_route, resolve_storefront_topic_route,
};
pub use ui::ForumView;
pub use ui::leptos::ForumBlockLayout;

#[cfg(test)]
mod contract_tests;
