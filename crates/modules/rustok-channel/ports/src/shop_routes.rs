use async_trait::async_trait;
use rustok_api::{ChannelContext, PortContext, PortError};

pub const DEFAULT_SHOP_SEGMENT: &str = "shop";
pub const LEGACY_SHOP_URLS_SETTING: &str = "storefront_shop_urls";
pub const MAX_ROUTE_LOCALES: usize = 128;

const RESERVED_SEGMENTS: &[&str] = &[
    "account",
    "admin",
    "api",
    "assets",
    "blog",
    "brands",
    "cart",
    "checkout",
    "forum",
    "forms",
    "graphql",
    "messages",
    "modules",
    "notifications",
    "orders",
    "pages",
    "pricing",
    "products",
    "profiles",
    "richtext",
    "search",
];

/// Single safe relative segment. Its locale prefix and origin are host-owned.
pub fn normalize_shop_segment(value: &str, site_locales: &[String]) -> Option<String> {
    normalize_section_segment(value, site_locales, DEFAULT_SHOP_SEGMENT)
}

/// A section may explicitly select its own built-in address to stop inheritance.
pub fn normalize_section_segment(
    value: &str,
    site_locales: &[String],
    default_segment: &str,
) -> Option<String> {
    let trimmed = value.trim();
    let candidate = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let segment = rustok_api::tenant_slug::validate_tenant_slug(candidate).ok()?;
    if !candidate.eq_ignore_ascii_case(&segment)
        || segment.ends_with('-')
        || segment.contains("--")
        || (segment != default_segment
            && (RESERVED_SEGMENTS.contains(&segment.as_str()) || segment == DEFAULT_SHOP_SEGMENT))
        || site_locales
            .iter()
            .any(|locale| locale.eq_ignore_ascii_case(&segment))
    {
        return None;
    }
    Some(segment)
}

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

#[cfg(test)]
mod routing_tests {
    use super::*;
    #[test]
    fn shop_route_policy_rejects_reserved_locale_and_noncanonical_segments() {
        let locales = vec!["en".to_string(), "ru".to_string()];
        for invalid in [
            "api", "blog", "ru", "/admin", "foo--bar", "foo-", "//shop", "a/b", "%2f", "K", "a b",
        ] {
            assert!(
                normalize_shop_segment(invalid, &locales).is_none(),
                "{invalid}"
            );
        }
        assert_eq!(
            normalize_shop_segment(" /Shopper ", &locales).as_deref(),
            Some("shopper")
        );
        assert_eq!(
            normalize_shop_segment("shop", &locales).as_deref(),
            Some("shop")
        );
        assert_eq!(
            normalize_section_segment("blog", &locales, "blog").as_deref(),
            Some("blog")
        );
    }
}
