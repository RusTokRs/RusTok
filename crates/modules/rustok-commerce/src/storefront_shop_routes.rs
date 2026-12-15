/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::{collections::HashSet, sync::Arc, time::Duration};

use rustok_api::{
    ChannelContext, HostRuntimeContext, PortActor, PortContext, PortError, RequestContext,
    TenantLocale,
};
use rustok_channel::ChannelService;
pub use rustok_channel::homepage_web_routing::{
    DEFAULT_SHOP_SEGMENT, LEGACY_SHOP_URLS_SETTING as SHOP_URLS_SETTING,
};
use rustok_channel::homepage_web_routing::{MAX_ROUTE_LOCALES, normalize_shop_segment};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use rustok_tenant::{TenantError, TenantService};
use sea_orm::DatabaseConnection;
use serde_json::{Map, Value};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, async_graphql::SimpleObject)]
pub struct ShopLocaleRoute {
    pub locale: String,
    pub segment: String,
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
        let segment = normalize_shop_segment(value, site_locales).ok_or_else(|| {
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
                .and_then(|value| normalize_shop_segment(value, locales))
                .unwrap_or_else(|| DEFAULT_SHOP_SEGMENT.to_owned());
            ShopLocaleRoute { locale, segment }
        })
        .collect()
}

/// Resolve the admitted Web target over its own channel defaults.
pub async fn read_shop_routes(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locales: &[String],
    selected: Option<&ChannelContext>,
) -> Result<Vec<ShopLocaleRoute>, TenantError> {
    let channels = ChannelService::new(db.clone());
    if let Some(selected) = selected {
        let routing = channels.storefront_homepage_web_routing(tenant_id, selected).await
            .map_err(|_| TenantError::Validation("Channel Shop addresses are unavailable".into()))?;
        let settings = serde_json::json!({ (SHOP_URLS_SETTING): routing.shop_segments });
        return Ok(project_shop_routes(&settings, locales));
    }
    let (_, configured_channels) = channels.list_channels(tenant_id, 1, 1).await
        .map_err(|_| TenantError::Validation("Shop channel is unavailable".into()))?;
    if configured_channels != 0 {
        return Ok(project_shop_routes(&Value::Null, locales));
    }
    // Compatibility for old installations with no Channel records at all.
    let module = TenantService::new(db.clone())
        .find_tenant_module(tenant_id, "commerce")
        .await?;
    if module.as_ref().is_some_and(|record| record.enabled == Some(false)) {
        return Ok(Vec::new());
    }
    let settings = module.map(|record| record.settings).unwrap_or_default();
    Ok(project_shop_routes(&settings, locales))
}

/// Shop routing requires both modules on the exact, live Channel identity from
/// the trusted request. The route settings read remains a separate owner operation.
pub async fn shop_route_channel_admitted(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    let channel = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(true),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.trim().is_empty() => {
            ChannelPublicModuleSelector::IdAndSlug {
                id,
                slug: slug.to_owned(),
            }
        }
        _ => return Ok(false),
    };
    let provider = host
        .and_then(|host| host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>())
        .ok_or_else(|| {
            PortError::unavailable(
                "commerce.shop_channel_provider_unavailable",
                "Shop channel availability is temporarily unavailable",
            )
        })?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce"),
        request.locale.as_str(),
        request.correlation_id.as_str(),
    )
    .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
    .with_deadline(Duration::from_secs(2));
    for module in ["commerce", "product"] {
        let enabled = provider
            .is_public_module_available(
                context.clone(),
                ReadChannelPublicModule {
                    channel: channel.clone(),
                    module_slug: module.into(),
                },
            )
            .await?;
        if !enabled {
            return Ok(false);
        }
    }
    Ok(true)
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

    struct TestChannel {
        tenant: Uuid,
        channel: Uuid,
        product_enabled: bool,
        modules: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ChannelPublicModuleReadPort for TestChannel {
        async fn is_public_module_available(
            &self,
            context: PortContext,
            request: ReadChannelPublicModule,
        ) -> Result<bool, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor, PortActor::service("commerce"));
            assert_eq!(context.locale, "en");
            assert_eq!(context.correlation_id, "shop-test");
            assert_eq!(context.deadline_ms, Some(2_000));
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_PUBLIC_MODULE_READ_CLAIM)
            );
            self.modules
                .lock()
                .unwrap()
                .push(request.module_slug.clone());
            let exact_pair = ChannelPublicModuleSelector::IdAndSlug {
                id: self.channel,
                slug: "web".into(),
            };
            Ok(request.channel == exact_pair
                && (request.module_slug == "commerce" || self.product_enabled))
        }
    }

    #[tokio::test]
    async fn shop_route_checks_exact_channel_and_both_modules_through_host_port() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let request = RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: Some(channel),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "shop-test".into(),
        };
        assert_eq!(
            shop_route_channel_admitted(None, tenant, &request)
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Unavailable,
        );
        assert!(
            !shop_route_channel_admitted(None, Uuid::new_v4(), &request)
                .await
                .unwrap()
        );
        let partial = RequestContext {
            channel_slug: None,
            ..request.clone()
        };
        assert!(
            !shop_route_channel_admitted(None, tenant, &partial)
                .await
                .unwrap()
        );
        let unscoped = RequestContext {
            channel_id: None,
            ..partial
        };
        assert!(
            shop_route_channel_admitted(None, tenant, &unscoped)
                .await
                .unwrap()
        );
        for product_enabled in [false, true] {
            let provider = Arc::new(TestChannel {
                tenant,
                channel,
                product_enabled,
                modules: Default::default(),
            });
            let port: Arc<dyn ChannelPublicModuleReadPort> = provider.clone();
            let host = HostRuntimeContext::new(db.clone()).with_shared_value(port);
            assert_eq!(
                shop_route_channel_admitted(Some(&host), tenant, &request)
                    .await
                    .unwrap(),
                product_enabled,
            );
            let stale = RequestContext {
                channel_slug: Some("previous".into()),
                ..request.clone()
            };
            assert!(
                !shop_route_channel_admitted(Some(&host), tenant, &stale)
                    .await
                    .unwrap()
            );
            assert_eq!(
                *provider.modules.lock().unwrap(),
                ["commerce", "product", "commerce"]
            );
        }
    }
}
