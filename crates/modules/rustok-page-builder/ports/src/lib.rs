//! Page Builder capability envelopes, contextual consumer ports, and reviewed runtime identity.
//! No server, persistence, rendering adapter, or module lifecycle implementation is required.
pub mod dto;
pub mod preview_port;
pub mod publish_runtime;
pub mod service;

pub use publish_runtime::{
    PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_FORMAT, PageBuilderPublishRuntimeReviewError,
    PageBuilderReviewedPublishRuntime,
};
