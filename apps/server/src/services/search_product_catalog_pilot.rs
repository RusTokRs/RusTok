//! Boot-only selection for the single-scope Product Search rehearsal.

use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};

use crate::{
    common::settings::RustokSettings,
    error::{Error, Result},
};

use super::server_runtime_context::ServerRuntimeContext;

pub(super) fn configure(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    settings: &RustokSettings,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    let Some(configured) = &settings.search.product_catalog_pilot else {
        return Ok(());
    };
    #[cfg(not(feature = "mod-product"))]
    {
        let _ = (ctx, registry, configured, extensions);
        Err(Error::BadRequest(
            "Product Search pilot requires a build with mod-product".into(),
        ))
    }
    #[cfg(feature = "mod-product")]
    {
        use crate::common::settings::EventDeliveryProfile;
        use rustok_search::product_channel_projection::ProductChannelProjectionScope;

        if !settings.runtime.serves_http()
            || !settings.runtime.runs_background_workers()
            || !settings.rate_limit.enabled
            || !settings.features.search_indexing
            || !settings.events.sales_channel_index_refresh_enabled
            || settings.events.delivery_profile != EventDeliveryProfile::Outbox
            || !super::event_bus::durable_transactional_writer_available(ctx)
            || ![
                "search",
                "channel",
                "commerce",
                "product",
                "pricing",
                "inventory",
                "taxonomy",
            ]
            .iter()
            .all(|module| registry.contains(module))
        {
            return Err(Error::BadRequest(
                "Product Search pilot requires Full host mode, durable Outbox, Search indexing and rate limits, SalesChannel refresh and all embedded catalog owners".into(),
            ));
        }
        if configured.tenant_id.is_nil()
            || configured.channel_id.is_nil()
            || configured.channel_slug.is_empty()
            || configured.channel_slug.trim() != configured.channel_slug
            || configured.channel_slug.len() > 100
            || configured.channel_slug.chars().any(char::is_control)
            || rustok_api::locale::normalize_locale_tag(&configured.locale).as_deref()
                != Some(configured.locale.as_str())
        {
            return Err(Error::BadRequest(
                "Product Search pilot requires a valid exact tenant, Channel and locale".into(),
            ));
        }
        type Channel = std::sync::Arc<
            dyn rustok_channel_ports::ChannelActiveIdentityTransactionReadPort<
                    sea_orm::DatabaseTransaction,
                >,
        >;
        if !extensions.contains::<Option<Channel>>() && !extensions.contains::<Channel>() {
            extensions.insert(Some(
                rustok_channel::in_process_active_identity_transaction_read_port(),
            ));
        }
        rustok_distribution::product_search::configure_product_catalog_pilot(
            extensions,
            ctx.db(),
            ProductChannelProjectionScope {
                tenant_id: configured.tenant_id,
                channel_id: configured.channel_id,
                channel_slug: configured.channel_slug.clone(),
                locale: configured.locale.clone(),
            },
        )
        .map_err(|error| {
            Error::BadRequest(format!("Product Search pilot cannot be composed: {error}"))
        })
    }
}

pub(super) async fn prepare(extensions: &ModuleRuntimeExtensions) -> Result<()> {
    #[cfg(not(feature = "mod-product"))]
    let _ = extensions;
    #[cfg(feature = "mod-product")]
    if let Some(enrollment) = extensions
        .get::<std::sync::Arc<rustok_distribution::product_search::ProductCatalogPilotEnrollment>>()
    {
        enrollment.ensure_enrolled().await.map_err(|error| {
            Error::Message(format!(
                "Product Search pilot scope was not prepared: {error}"
            ))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::SearchSettings;

    #[tokio::test]
    async fn omitted_pilot_has_no_runtime_requirements() {
        let settings = RustokSettings::default();
        assert!(settings.search.product_catalog_pilot.is_none());
        let ctx = ServerRuntimeContext::new(Default::default(), settings.clone());
        let mut extensions = ModuleRuntimeExtensions::default();
        configure(&ctx, &ModuleRegistry::new(), &settings, &mut extensions).unwrap();
        prepare(&extensions).await.unwrap();
        assert!(!extensions.contains::<
            rustok_search::storefront_product_catalog::SharedStorefrontProductCatalogSearch,
        >());
    }

    #[test]
    fn rejects_invalid_pilot_setting_and_unprepared_host() {
        let scope = serde_json::json!({
            "tenant_id": "00000000-0000-0000-0000-000000000001",
            "channel_id": "00000000-0000-0000-0000-000000000002",
            "channel_slug": "beta",
            "locale": "en"
        });
        let mut invalid = scope.clone();
        invalid["tenant_slug"] = serde_json::json!("cannot-override-runtime");
        assert!(
            serde_json::from_value::<SearchSettings>(
                serde_json::json!({ "product_catalog_pilot": invalid }),
            )
            .is_err()
        );
        let search = serde_json::from_value::<SearchSettings>(
            serde_json::json!({ "product_catalog_pilot": scope }),
        )
        .unwrap();
        let settings = RustokSettings {
            search,
            ..Default::default()
        };
        let ctx = ServerRuntimeContext::new(Default::default(), settings.clone());
        assert!(
            configure(
                &ctx,
                &ModuleRegistry::new(),
                &settings,
                &mut ModuleRuntimeExtensions::default()
            )
            .is_err()
        );
    }
}
