use async_trait::async_trait;
use rustok_api::{ChannelContext, PortContext, PortError};

pub const CHANNEL_SHOP_ROUTES_READ_CLAIM: &str = "channel:shop_routes:read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelShopLocaleRoute {
    pub locale: String,
    pub segment: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelShopRoutes {
    /// Canonical routes for the requested locales, in input order.
    Resolved(Vec<ChannelShopLocaleRoute>),
    /// Only for an unscoped request when the tenant has no Channel records,
    /// including inactive records. Consumers may then read legacy settings.
    TenantWithoutChannels,
}

/// Reads effective Shop routes for a trusted selection. It does not authorize
/// Commerce or Product availability. A stale selection is an error, never a
/// signal to read legacy tenant settings.
#[async_trait]
pub trait ChannelShopRoutesReadPort: Send + Sync {
    async fn read_shop_routes(
        &self,
        context: PortContext,
        selected: Option<&ChannelContext>,
        locales: &[String],
    ) -> Result<ChannelShopRoutes, PortError>;
}
