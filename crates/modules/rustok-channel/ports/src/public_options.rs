use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const CHANNEL_PUBLIC_OPTIONS_READ_CLAIM: &str = "channel:public_options:read";

/// Channel-owned display fields for a public selector. Every option is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveChannelOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub is_default: bool,
}

/// Read the complete active directory for the tenant in the trusted service
/// context, in owner order and with the owner's tenant display locale. This is
/// not module admission or an admin channel catalog. The call requires the
/// dedicated claim and a nonzero deadline of at most 30 seconds.
#[async_trait]
pub trait ChannelPublicOptionsReadPort: Send + Sync {
    async fn list_active_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<ActiveChannelOption>, PortError>;
}
