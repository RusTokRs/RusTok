use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const CHANNEL_ACTIVE_IDENTITY_READ_CLAIM: &str = "channel:active_identity:read";

/// Checks an exact active Channel in the tenant from a trusted service context.
/// Requires the dedicated claim and a nonzero deadline of at most 30 seconds.
/// Returns false for unknown, foreign, or inactive Channels. Does not evaluate
/// storefront visibility or the public policy of any module.
#[async_trait]
pub trait ChannelActiveIdentityReadPort: Send + Sync {
    async fn is_channel_active(
        &self,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<bool, PortError>;
}
