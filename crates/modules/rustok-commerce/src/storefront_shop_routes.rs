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
use rustok_channel_ports::{
    CHANNEL_SHOP_ROUTES_READ_CLAIM, ChannelShopRoutes, ChannelShopRoutesReadPort,
};
pub use rustok_channel_ports::{
    DEFAULT_SHOP_SEGMENT, LEGACY_SHOP_URLS_SETTING as SHOP_URLS_SETTING,
};
use rustok_channel_ports::{MAX_ROUTE_LOCALES, normalize_shop_segment};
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
    let map = raw
        .as_object()
        .ok_or_else(|| "Shop URLs must be an object keyed by language".to_owned())?;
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
            return Err(format!(
                "Shop URLs contain more than one entry for {locale}"
            ));
        }
        let value = value
            .as_str()
            .ok_or_else(|| format!("Shop URL for {locale} must be text"))?;
        if value.trim().is_empty() {
            continue;
        }
        let segment = normalize_shop_segment(value, site_locales).ok_or_else(|| {
            format!(
                "Shop URL for {locale} must be one available path segment, for example /shopper"
            )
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
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    locales: &[String],
    selected: Option<&ChannelContext>,
) -> Result<Vec<ShopLocaleRoute>, PortError> {
    let unavailable = || {
        PortError::unavailable(
            "commerce.shop_routes_unavailable",
            "Channel Shop addresses are unavailable",
        )
    };
    if tenant_id.is_nil()
        || selected.is_some_and(|channel| {
            channel.tenant_id != tenant_id
                || channel.id.is_nil()
                || !channel.is_active
                || channel.status != "active"
        })
    {
        return Err(unavailable());
    }
    let host = host.ok_or_else(unavailable)?;
    type ShopRoutesRead = Arc<dyn ChannelShopRoutesReadPort>;
    let port = host
        .shared_get::<Option<ShopRoutesRead>>()
        .unwrap_or_else(|| host.shared_get::<ShopRoutesRead>())
        .ok_or_else(unavailable)?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce.shop-routes"),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        format!("commerce.shop-routes:{tenant_id}"),
    )
    .with_claim(CHANNEL_SHOP_ROUTES_READ_CLAIM)
    .with_deadline(Duration::from_secs(2));
    match tokio::time::timeout(
        Duration::from_secs(2),
        port.read_shop_routes(context, selected, locales),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?
    {
        ChannelShopRoutes::Resolved(rows) => {
            // Owner returns the canonical, deduplicated locales in request order.
            // A selected adapter cannot inject an unsafe route or omit/replace a language.
            let mut seen = HashSet::new();
            let expected: Vec<_> = locales
                .iter()
                .filter_map(|raw| TenantLocale::new(raw).ok())
                .map(TenantLocale::into_inner)
                .filter(|locale| seen.insert(locale.clone()))
                .collect();
            if rows.len() != expected.len()
                || rows.iter().zip(&expected).any(|(row, locale)| {
                    &row.locale != locale
                        || normalize_shop_segment(&row.segment, locales).as_deref()
                            != Some(row.segment.as_str())
                })
            {
                return Err(unavailable());
            }
            return Ok(rows
                .into_iter()
                .map(|row| ShopLocaleRoute {
                    locale: row.locale,
                    segment: row.segment,
                })
                .collect());
        }
        ChannelShopRoutes::TenantWithoutChannels if selected.is_none() => {}
        ChannelShopRoutes::TenantWithoutChannels => return Err(unavailable()),
    }
    // Compatibility for old installations confirmed by Channel to have no records.
    // Static module settings belong to the platform control-plane, not Tenant
    // storage or Channel. An unavailable selected settings reader is not a
    // declaration of default settings.
    type Settings = rustok_api::SharedStaticModuleSettingsReader;
    let settings = host
        .shared_get::<Option<Settings>>()
        .unwrap_or_else(|| host.shared_get::<Settings>())
        .ok_or_else(unavailable)?;
    let module = tokio::time::timeout(
        Duration::from_secs(2),
        settings.settings(tenant_id, "commerce"),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if module
        .as_ref()
        .is_some_and(|record| record.enabled == Some(false))
    {
        return Ok(Vec::new());
    }
    let settings = module.map(|record| record.settings).unwrap_or_default();
    Ok(project_shop_routes(&settings, locales))
}

/// Shop routing verifies the exact, live Channel identity from
/// the trusted request. The route settings read remains a separate owner operation.
pub async fn shop_route_channel_admitted(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    crate::storefront_channel::public_channel_identity_available(host, tenant_id, request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_channel_ports::{
        ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
        ChannelSelection,
    };
    use serde_json::json;

    #[test]
    fn exact_localized_routes_are_independent() {
        let locales = ["en".into(), "ru".into(), "fr".into()];
        let mut settings =
            json!({ "storefront_shop_urls": {"en": "/Shopper", "ru": "magazin", "fr": ""} });
        normalize_shop_url_settings(&mut settings, &locales).unwrap();
        assert_eq!(
            settings,
            json!({ "storefront_shop_urls": {"en": "shopper", "ru": "magazin"} })
        );
        let segments: Vec<_> = project_shop_routes(&settings, &locales)
            .into_iter()
            .map(|entry| entry.segment)
            .collect();
        assert_eq!(segments, ["shopper", "magazin", "shop"]);
    }

    #[test]
    fn cannot_claim_platform_or_locale_roots_or_external_paths() {
        let locales = ["en".into(), "ru".into()];
        for segment in [
            "blog",
            "products",
            "account",
            "ru",
            "https://example.com",
            "//elsewhere",
            "/two/parts",
            "/ shopper",
            "shopper?cart=1",
            "%2fshopper",
            "../shopper",
            "shop--here",
            "shopper-",
        ] {
            let mut settings = json!({ "storefront_shop_urls": {"en": segment} });
            assert!(normalize_shop_url_settings(&mut settings, &locales).is_err());
            assert_eq!(project_shop_routes(&settings, &locales)[0].segment, "shop");
        }
    }

    struct ShopRoutes(ChannelShopRoutes);

    #[async_trait::async_trait]
    impl ChannelShopRoutesReadPort for ShopRoutes {
        async fn read_shop_routes(
            &self,
            context: PortContext,
            _: Option<&ChannelContext>,
            locales: &[String],
        ) -> Result<ChannelShopRoutes, PortError> {
            assert_eq!(context.actor, PortActor::service("commerce.shop-routes"));
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_SHOP_ROUTES_READ_CLAIM)
            );
            assert_eq!(locales, ["en"]);
            Ok(self.0.clone())
        }
    }

    struct SelectedSettings {
        tenant: Uuid,
        snapshot: Option<rustok_api::StaticModuleSettingsSnapshot>,
        calls: std::sync::atomic::AtomicUsize,
    }
    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsReader for SelectedSettings {
        async fn settings(
            &self,
            tenant_id: Uuid,
            slug: &str,
        ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError> {
            assert_eq!(tenant_id, self.tenant);
            assert_eq!(slug, "commerce");
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.snapshot.clone())
        }
    }

    #[tokio::test]
    async fn shop_route_legacy_settings_require_owner_confirmation() {
        use rustok_api::ChannelResolutionSource;
        use rustok_channel_ports::ChannelShopLocaleRoute;
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        db.execute_unprepared(
            "CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL);
             CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants;
             CREATE TABLE tenant_modules (
                allowed BOOLEAN NOT NULL DEFAULT TRUE, id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL,
                enabled BOOLEAN, settings TEXT, created_at TEXT, updated_at TEXT
            )",
        )
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants(id) VALUES (?)",
            [tenant.to_string().into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) VALUES (?, ?, 'commerce', 1, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                Uuid::new_v4().to_string().into(),
                tenant.to_string().into(),
                json!({"storefront_shop_urls":{"en":"legacy-store"}}).to_string().into(),
            ],
        )).await.unwrap();
        let host = |projection| {
            let port: Arc<dyn ChannelShopRoutesReadPort> = Arc::new(ShopRoutes(projection));
            HostRuntimeContext::new(db.clone())
                .with_shared_value(port)
                .with_shared_value(rustok_api::SharedStaticModuleSettingsReader(Arc::new(
                    rustok_modules::DatabaseStaticModuleSettingsReader::new(db.clone()),
                )))
        };
        let absent = HostRuntimeContext::new(db.clone());
        let locales = ["en".to_string()];
        assert!(
            read_shop_routes(Some(&absent), tenant, &locales, None)
                .await
                .is_err()
        );
        let configured = host(ChannelShopRoutes::Resolved(vec![ChannelShopLocaleRoute {
            locale: "en".into(),
            segment: "shop".into(),
        }]));
        assert_eq!(
            read_shop_routes(Some(&configured), tenant, &locales, None)
                .await
                .unwrap()[0]
                .segment,
            "shop",
        );

        let explicitly_absent = configured
            .clone()
            .with_shared_value::<Option<Arc<dyn ChannelShopRoutesReadPort>>>(None);
        assert!(
            read_shop_routes(Some(&explicitly_absent), tenant, &locales, None)
                .await
                .is_err()
        );
        for rows in [
            vec![],
            vec![ChannelShopLocaleRoute {
                locale: "fr".into(),
                segment: "shop".into(),
            }],
            vec![ChannelShopLocaleRoute {
                locale: "en".into(),
                segment: "/admin".into(),
            }],
            vec![ChannelShopLocaleRoute {
                locale: "en".into(),
                segment: "SHOP".into(),
            }],
        ] {
            assert!(
                read_shop_routes(
                    Some(&host(ChannelShopRoutes::Resolved(rows))),
                    tenant,
                    &locales,
                    None
                )
                .await
                .is_err()
            );
        }

        let no_channels = host(ChannelShopRoutes::TenantWithoutChannels);
        let withheld = no_channels
            .clone()
            .with_shared_value::<Option<rustok_api::SharedStaticModuleSettingsReader>>(None);
        assert!(
            read_shop_routes(Some(&withheld), tenant, &locales, None)
                .await
                .is_err()
        );
        let unbound_settings = HostRuntimeContext::new(db.clone()).with_shared_value(Arc::new(
            ShopRoutes(ChannelShopRoutes::TenantWithoutChannels),
        )
            as Arc<dyn ChannelShopRoutesReadPort>);
        assert!(
            read_shop_routes(Some(&unbound_settings), tenant, &locales, None)
                .await
                .is_err()
        );
        assert_eq!(
            read_shop_routes(Some(&no_channels), tenant, &locales, None)
                .await
                .unwrap()[0]
                .segment,
            "legacy-store",
        );
        for (snapshot, expected) in [
            (
                Some(rustok_api::StaticModuleSettingsSnapshot {
                    enabled: Some(true),
                    settings: json!({"storefront_shop_urls":{"en":"selected-store"}}),
                }),
                Some("selected-store"),
            ),
            (
                Some(rustok_api::StaticModuleSettingsSnapshot {
                    enabled: Some(false),
                    settings: json!({"storefront_shop_urls":{"en":"hidden-store"}}),
                }),
                None,
            ),
            (None, Some(DEFAULT_SHOP_SEGMENT)),
        ] {
            let selected_reader = Arc::new(SelectedSettings {
                tenant,
                snapshot,
                calls: Default::default(),
            });
            let selected_host = no_channels.clone().with_shared_value(Some(
                rustok_api::SharedStaticModuleSettingsReader(selected_reader.clone()),
            ));
            let routes = read_shop_routes(Some(&selected_host), tenant, &locales, None)
                .await
                .unwrap();
            assert_eq!(routes.first().map(|row| row.segment.as_str()), expected);
            assert_eq!(
                selected_reader
                    .calls
                    .load(std::sync::atomic::Ordering::SeqCst),
                1
            );
        }
        let selected = ChannelContext {
            id: Uuid::new_v4(),
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            is_active: true,
            status: "active".into(),
            target_type: None,
            target_value: None,
            settings: serde_json::Value::Null,
            resolution_source: ChannelResolutionSource::Host,
            resolution_trace: Vec::new(),
        };
        assert!(
            read_shop_routes(Some(&no_channels), tenant, &locales, Some(&selected))
                .await
                .is_err()
        );
    }

    struct TestChannel {
        tenant: Uuid,
        channel: Uuid,
        channel_active: bool,
        calls: std::sync::Mutex<Vec<ChannelSelection>>,
    }

    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for TestChannel {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor, PortActor::service("commerce"));
            assert_eq!(context.locale, "en");
            assert_eq!(context.correlation_id, "shop-test");
            assert_eq!(context.deadline_ms, Some(2_000));
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
            );
            self.calls.lock().unwrap().push(selector.clone());
            let exact_pair = ChannelSelection::IdAndSlug {
                id: self.channel,
                slug: "web".into(),
            };
            if selector != exact_pair || !self.channel_active {
                return Err(PortError::not_found(
                    "channel.inactive",
                    "Channel not found",
                ));
            }
            Ok(ActiveChannelSelection {
                tenant_id: self.tenant,
                id: self.channel,
                slug: "web".into(),
            })
        }
    }

    #[tokio::test]
    async fn shop_route_checks_exact_channel_through_host_port() {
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
        for channel_active in [false, true] {
            let provider = Arc::new(TestChannel {
                tenant,
                channel,
                channel_active,
                calls: Default::default(),
            });
            let port: Arc<dyn ActiveChannelSelectionPort> = provider.clone();
            let host = HostRuntimeContext::new(db.clone()).with_shared_value(port);
            assert_eq!(
                shop_route_channel_admitted(Some(&host), tenant, &request)
                    .await
                    .unwrap(),
                channel_active,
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
                *provider.calls.lock().unwrap(),
                [
                    ChannelSelection::IdAndSlug {
                        id: channel,
                        slug: "web".into()
                    },
                    ChannelSelection::IdAndSlug {
                        id: channel,
                        slug: "previous".into()
                    }
                ]
            );
        }
    }
}
