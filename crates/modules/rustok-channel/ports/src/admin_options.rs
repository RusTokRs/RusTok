use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const CHANNEL_ADMIN_OPTIONS_READ_CLAIM: &str = "channel:admin_options:read";

/// Narrow Channel-owned directory row for authenticated administration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminChannelOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    pub is_default: bool,
}

/// Read all active and inactive Channel options for the trusted tenant, in
/// owner order and display locale. The host grants this claim only after
/// authorizing the authenticated user for the calling administration surface.
/// Requires a nonzero deadline of at most 30 seconds.
#[async_trait]
pub trait ChannelAdminOptionsReadPort: Send + Sync {
    async fn list_admin_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<AdminChannelOption>, PortError>;
}
