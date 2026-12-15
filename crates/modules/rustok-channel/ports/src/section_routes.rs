use async_trait::async_trait;
use rustok_api::{ChannelContext, PortContext, PortError};

pub const CHANNEL_SECTION_ROUTES_READ_CLAIM: &str = "channel:section_routes:read";
pub const DEFAULT_BLOG_SEGMENT: &str = "blog";
pub const DEFAULT_FORUM_SEGMENT: &str = "forum";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelSectionAliases {
    pub locale: String,
    pub blog_segment: Option<String>,
    pub forum_segment: Option<String>,
}

/// Projects only valid non-default aliases for the admitted locales, in the
/// caller's order. Uses the current Channel and its verified Web target.
/// The caller still owns public module admission for Pages, Blog and Forum.
#[async_trait]
pub trait ChannelSectionRoutesReadPort: Send + Sync {
    async fn read_section_aliases(
        &self,
        context: PortContext,
        selected: &ChannelContext,
        locales: &[String],
    ) -> Result<Vec<ChannelSectionAliases>, PortError>;
}
