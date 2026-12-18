//! # RusToK Blog Storefront
//!
//! Leptos storefront UI package for the `rustok-blog` module.
//! Provides published post viewing, RSS feed generation, and comment thread integrations.

#![recursion_limit = "512"]

mod core;
pub use core::comments_pagination;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub use core::{build_draft_preview_copy, parse_preview_token_from_fragment};
mod i18n;
mod model;
mod transport;
mod ui;

#[cfg(feature = "comment-island")]
pub use model::BlogDiscussionProps;
#[cfg(feature = "comment-island")]
pub use ui::BlogDiscussion;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub use ui::BlogDraftPreview;
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
pub use ui::BlogView;

#[cfg(feature = "ssr")]
pub use transport::feed::render_rss_feed;
#[cfg(feature = "ssr")]
pub use ui::leptos::BlogEditorialContent;
#[cfg(feature = "ssr")]
pub use core::editorial::EditorialByline;

/// Host-resolved Blog index for links in a detail view. Does not move article URLs.
#[cfg(any(feature = "ssr", not(feature = "comment-island")))]
#[derive(Clone)]
pub struct BlogIndexHref(pub String);

#[cfg(test)]
mod tests;
