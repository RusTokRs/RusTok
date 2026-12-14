/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::collections::HashSet;

use rustok_api::{RequestContext, TenantLocale};
use rustok_channel::{ChannelError, ChannelService};
use rustok_core::tenant_validation::TenantIdentifierValidator;
use rustok_tenant::{TenantError, TenantService};
use sea_orm::DatabaseConnection;
use serde_json::{Map, Value};
use uuid::Uuid;

pub const DEFAULT_SHOP_SEGMENT: &str = "shop";
pub const SHOP_URLS_SETTING: &str = "storefront_shop_urls";
const MAX_ROUTE_LOCALES: usize = 128;

// Public first segments owned by the web shells or another section. Keep this
// union limited to root route families; nested Page slugs remain Pages-owned.
const RESERVED_SEGMENTS: &[&str] = &[
    "account", "admin", "api", "assets", "blog", "brands", "cart", "checkout",
    "forum", "forms", "graphql", "messages", "modules", "notifications", "orders",
    "pages", "pricing", "products", "profiles", "richtext", "search",
];

#[derive(Debug, Clone, PartialEq, Eq, async_graphql::SimpleObject)]
pub struct ShopLocaleRoute {
    pub locale: String,
    pub segment: String,
}

fn normalize_segment(value: &str, site_locales: &[String]) -> Option<String> {
    let trimmed = value.trim();
    let candidate = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let segment = TenantIdentifierValidator::validate_slug(candidate).ok()?;
    // No trimming a second time after removing the leading slash.
    if !candidate.eq_ignore_ascii_case(&segment)
        || segment.ends_with('-')
        || segment.contains("--")
        || RESERVED_SEGMENTS.contains(&segment.as_str())
        || site_locales.iter().any(|locale| locale.eq_ignore_ascii_case(&segment))
    {
        return None;
    }
    Some(segment)
}

/// Validate and canonicalize the operator input. A blank value removes its override;
/// disabled languages can retain their parked values, but are never routed.
pub fn normalize_shop_url_settings(
    settings: &mut Value,
    site_locales: &[String],
) -> Result<(), String> {
    let Some(raw) = settings.get_mut(SHOP_URLS_SETTING) else {
        return Ok(());
    };
    let map = raw.as_object().ok_or_else(|| "Shop URLs must be an object keyed by language".to_owned())?;
    if map.len() > MAX_ROUTE_LOCALES {
        return Err("Too many localized Shop URLs".to_owned());
    }

    let mut seen = HashSet::with_capacity(map.len());
    let mut normalized = Map::new();
    for (key, value) in map {
        let locale = TenantLocale::new(key)
            .map_err(|_| "Shop URLs contain an invalid language code".to_owned())?
            .into_inner();
        if !seen.insert(locale.clone()) {
            return Err(format!("Shop URLs contain more than one entry for {locale}"));
        }
        let value = value.as_str().ok_or_else(|| format!("Shop URL for {locale} must be text"))?;
        if value.trim().is_empty() {
            continue;
        }
        let segment = normalize_segment(value, site_locales).ok_or_else(|| {
            format!("Shop URL for {locale} must be one available path segment, for example /shopper")
        })?;
        if segment != DEFAULT_SHOP_SEGMENT {
            normalized.insert(locale, Value::String(segment));
        }
    }
    *raw = Value::Object(normalized);
    Ok(())
}

fn project_shop_routes(settings: &Value, locales: &[String]) -> Vec<ShopLocaleRoute> {
    let mut seen = HashSet::new();
    locales
        .iter()
        .filter_map(|raw| TenantLocale::new(raw).ok())
        .map(TenantLocale::into_inner)
        .filter(|locale| seen.insert(locale.clone()))
        .map(|locale| {
            let segment = settings
                .get(SHOP_URLS_SETTING)
                .and_then(|settings| settings.get(locale.as_str()))
                .and_then(Value::as_str)
                .and_then(|value| normalize_segment(value, locales))
                .unwrap_or_else(|| DEFAULT_SHOP_SEGMENT.to_owned());
            ShopLocaleRoute { locale, segment }
        })
        .collect()
}

/// Load tenant-owned route settings after the host admits this shop and its locale set.
pub async fn read_shop_routes(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locales: &[String],
) -> Result<Vec<ShopLocaleRoute>, TenantError> {
    let module = TenantService::new(db.clone())
        .find_tenant_module(tenant_id, "commerce")
        .await?;
    if module.as_ref().is_some_and(|record| record.enabled == Some(false)) {
        return Ok(Vec::new());
    }
    let settings = module.map(|record| record.settings).unwrap_or_default();
    Ok(project_shop_routes(&settings, locales))
}

/// The trusted request must use the same active tenant-owned channel for both modules.
pub async fn shop_route_channel_admitted(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, ChannelError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => Ok(true),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.is_empty() => {
            let channels = ChannelService::new(db.clone());
            if !channels
                .get_channel_by_slug(tenant_id, slug)
                .await?
                .is_some_and(|channel| channel.id == id && channel.slug == slug && channel.is_active)
            {
                return Ok(false);
            }
            for module in ["commerce", "product"] {
                if !channels.is_module_enabled_for_tenant(tenant_id, id, module).await? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_localized_routes_are_independent() {
        let locales = ["en".into(), "ru".into(), "fr".into()];
        let mut settings = json!({ "storefront_shop_urls": {"en": "/Shopper", "ru": "magazin", "fr": ""} });
        normalize_shop_url_settings(&mut settings, &locales).unwrap();
        assert_eq!(settings, json!({ "storefront_shop_urls": {"en": "shopper", "ru": "magazin"} }));
        let segments: Vec<_> = project_shop_routes(&settings, &locales)
            .into_iter().map(|entry| entry.segment).collect();
        assert_eq!(segments, ["shopper", "magazin", "shop"]);
    }

    #[test]
    fn cannot_claim_platform_or_locale_roots_or_external_paths() {
        let locales = ["en".into(), "ru".into()];
        for segment in [
            "blog", "products", "account", "ru", "https://example.com", "//elsewhere",
            "/two/parts", "/ shopper", "shopper?cart=1", "%2fshopper", "../shopper",
            "shop--here", "shopper-",
        ] {
            let mut settings = json!({ "storefront_shop_urls": {"en": segment} });
            assert!(normalize_shop_url_settings(&mut settings, &locales).is_err());
            assert_eq!(project_shop_routes(&settings, &locales)[0].segment, "shop");
        }
    }
}
