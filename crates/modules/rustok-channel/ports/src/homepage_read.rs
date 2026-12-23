use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const CHANNEL_HOMEPAGE_READ_CLAIM: &str = "channel:homepage:read";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelHomepageSlot {
    Site,
    Category,
    Shop,
    Blog,
    Forum,
    ForumCategory,
    ForumTopic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelHomepageSelection {
    pub id: Uuid,
    pub slug: String,
    /// From the host's verified Web selection, never from a client-supplied selector.
    pub web_domain: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelHomepageAssignment {
    Assigned {
        page_id: Uuid,
        /// Carried-over assignments may resolve the artifact in the tenant fallback locale.
        allow_locale_fallback: bool,
    },
    Unassigned,
    /// Only an unscoped tenant with no Channel records, including inactive ones.
    TenantWithoutChannels,
}

/// Reads a binding, not the Pages artifact or its visibility policy. The caller
/// must already have admitted the tenant, locale, channel and requested section.
/// A supplied Web domain must still be attached to the selected Channel.
/// An unattached target returns Unassigned, never inherited Channel or legacy
/// data. Only an explicitly channel-only selection may inherit its settings.
#[async_trait]
pub trait ChannelHomepageReadPort: Send + Sync {
    async fn read_homepage(
        &self,
        context: PortContext,
        selected: Option<&ChannelHomepageSelection>,
        slot: ChannelHomepageSlot,
    ) -> Result<ChannelHomepageAssignment, PortError>;
}
