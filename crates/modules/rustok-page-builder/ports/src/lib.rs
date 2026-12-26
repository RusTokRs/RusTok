//! Page Builder capability envelopes, contextual consumer ports, rollout/health policy,
//! reviewed runtime identity and portable scenario evidence.
//! No server, persistence, rendering adapter, or module lifecycle implementation is required.
pub mod dto;
pub mod health;
pub mod preview_port;
pub mod publish_runtime;
pub mod rollout;
pub mod scenario;
pub mod service;

pub use publish_runtime::{
    PAGE_BUILDER_PUBLISH_RUNTIME_REVIEW_FORMAT, PageBuilderPublishRuntimeReviewError,
    PageBuilderReviewedPublishRuntime,
};
