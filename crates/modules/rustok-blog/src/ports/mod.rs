//! Blog cross-boundary ports and orchestration bridge types.
//!
//! Exposes owner in-transaction commands and types for content orchestration
//! (`rustok-content-orchestration`) and cross-module boundaries without leaking
//! private persistence entities.

mod editorial_draft;
mod published_post;

#[derive(Clone, Copy)]
pub struct BlogEditorialDraftFactory(
    pub  fn(
        &rustok_api::HostRuntimeContext,
    ) -> Option<std::sync::Arc<dyn rustok_blog_ports::BlogEditorialDraftPort>>,
);

pub(crate) use editorial_draft::editorial_drafts as make_editorial_drafts;

pub use crate::services::orchestration::*;
pub use crate::services::tag::lock_tag_attachments_writer_in_tx;
pub use crate::services::taxonomy;
pub use crate::services::taxonomy::*;
pub use published_post::published_post_read_context;
