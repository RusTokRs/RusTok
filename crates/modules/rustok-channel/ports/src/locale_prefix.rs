use async_trait::async_trait;
use rustok_api::{ChannelContext, PortContext, PortError};

pub const CHANNEL_LOCALE_PREFIX_READ_CLAIM: &str = "channel:locale_prefix:read";

/// Reads the selected Channel's effective Web override, not tenant defaults.
/// A verified Web target may override the Channel default. `None` means
/// inherit the tenant policy; an error does not grant permission to hide the
/// prefix. The caller supplies a trusted service grant and bounded deadline.
#[async_trait]
pub trait ChannelLocalePrefixReadPort: Send + Sync {
    async fn hide_locale_prefix(
        &self,
        context: PortContext,
        selected: &ChannelContext,
    ) -> Result<Option<bool>, PortError>;
}
