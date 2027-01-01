use uuid::Uuid;

use std::collections::HashMap;
use std::time::Duration;

use rustok_api::{PortActor, PortContext, TenantContext};
use rustok_media_ports::MediaAssetReadPort;
use rustok_seo_targets::{
    SeoLoadedTargetRecord, SeoTargetLoadRequest, SeoTargetLoadScope, SeoTargetLoadTargetsRequest,
    SeoTargetOpenGraphRecord, SeoTargetRuntimeContext, SeoTargetSlug,
};

use crate::dto::{SeoAlternateLink, SeoImageAsset, SeoOpenGraph};
use crate::{SeoError, SeoResult};

use super::routing::locale_prefixed_path;
use super::{SeoService, TargetState};

impl SeoService {
    pub(super) async fn load_target_state(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: &str,
    ) -> SeoResult<Option<TargetState>> {
        self.load_target_state_with_scope(
            tenant,
            target_kind,
            target_id,
            locale,
            SeoTargetLoadScope::Authoring,
            None,
        )
        .await
    }

    pub(super) async fn load_route_target_state(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: &str,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<TargetState>> {
        self.load_target_state_with_scope(
            tenant,
            target_kind,
            target_id,
            locale,
            SeoTargetLoadScope::PublicRoute,
            channel_slug,
        )
        .await
    }

    pub(super) async fn load_target_state_with_scope(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        locale: &str,
        scope: SeoTargetLoadScope,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<TargetState>> {
        let Some(provider) = self.registry.get(&target_kind) else {
            return Ok(None);
        };
        if matches!(scope, SeoTargetLoadScope::PublicRoute)
            && !self
                .owner_module_enabled(tenant.id, provider.owner_module_slug())
                .await?
        {
            return Ok(None);
        }
        let record = provider
            .load_target(
                &self.target_runtime(),
                SeoTargetLoadRequest {
                    tenant_id: tenant.id,
                    default_locale: if matches!(scope, SeoTargetLoadScope::PublicRoute) {
                        self.delivery_default()
                    } else {
                        tenant.default_locale.as_str()
                    },
                    locale,
                    target_id,
                    scope,
                    channel_slug,
                },
            )
            .await
            .map_err(|error| {
                SeoError::validation(format!(
                    "SEO target provider `{}` failed to load target: {error}",
                    target_kind.as_str()
                ))
            })?;

        let Some(record) =
            record.and_then(|record| self.admit_target_record(scope, locale, record))
        else {
            return Ok(None);
        };
        Ok(Some(
            map_loaded_target_record(
                record,
                tenant.id,
                locale,
                self.media_asset_read_port.as_deref(),
            )
            .await,
        ))
    }

    fn admit_target_record(
        &self,
        scope: SeoTargetLoadScope,
        locale: &str,
        mut record: SeoLoadedTargetRecord,
    ) -> Option<SeoLoadedTargetRecord> {
        if matches!(scope, SeoTargetLoadScope::PublicRoute)
            && let Some(policy) = &self.publication
        {
            if !policy
                .exact_candidates(locale)
                .contains(&record.effective_locale)
            {
                return None;
            }
            record
                .alternates
                .retain(|alternate| policy.admits(&alternate.locale));
        }
        Some(record)
    }

    /// Batched counterpart of [`Self::load_target_state_with_scope`]: one provider
    /// call per target kind and scope, returning a state per requested id (absent ids
    /// are targets the provider does not serve — identical to the single-load `None`
    /// outcome). Providers default to a per-id walk and override with set-based
    /// queries (product ships one).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn load_target_states_batch(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        locale: &str,
        channel_slug: Option<&str>,
        scope: SeoTargetLoadScope,
        target_ids: &[Uuid],
    ) -> SeoResult<HashMap<Uuid, TargetState>> {
        if target_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let Some(provider) = self.registry.get(&target_kind) else {
            return Ok(HashMap::new());
        };
        if matches!(scope, SeoTargetLoadScope::PublicRoute)
            && !self
                .owner_module_enabled(tenant.id, provider.owner_module_slug())
                .await?
        {
            return Ok(HashMap::new());
        }
        let records = provider
            .load_targets(
                &self.target_runtime(),
                SeoTargetLoadTargetsRequest {
                    tenant_id: tenant.id,
                    default_locale: if matches!(scope, SeoTargetLoadScope::PublicRoute) {
                        self.delivery_default()
                    } else {
                        tenant.default_locale.as_str()
                    },
                    locale,
                    target_ids,
                    scope,
                    channel_slug,
                },
            )
            .await
            .map_err(|error| {
                SeoError::validation(format!(
                    "SEO target provider `{}` failed to load targets: {error}",
                    target_kind.as_str()
                ))
            })?;

        let mut states = HashMap::with_capacity(records.len());
        for (target_id, record) in records {
            if let Some(record) =
                record.and_then(|record| self.admit_target_record(scope, locale, record))
            {
                states.insert(
                    target_id,
                    map_loaded_target_record(
                        record,
                        tenant.id,
                        locale,
                        self.media_asset_read_port.as_deref(),
                    )
                    .await,
                );
            }
        }
        Ok(states)
    }

    pub(super) fn target_runtime(&self) -> SeoTargetRuntimeContext {
        SeoTargetRuntimeContext {
            runtime_extensions: self.runtime_extensions.clone(),
            publication: self.publication.clone(),
            db: self.db.clone(),
            event_bus: self.event_bus.clone(),
            static_settings_reader: self.static_settings_reader.clone(),
        }
    }
}

async fn map_loaded_target_record(
    record: SeoLoadedTargetRecord,
    tenant_id: Uuid,
    locale: &str,
    media_port: Option<&dyn MediaAssetReadPort>,
) -> TargetState {
    TargetState {
        target_kind: record.target_kind,
        target_id: record.target_id,
        requested_locale: record.requested_locale,
        effective_locale: record.effective_locale,
        title: record.title,
        description: record.description,
        canonical_path: record.canonical_route,
        alternates: record
            .alternates
            .into_iter()
            .map(|item| SeoAlternateLink {
                locale: item.locale.clone(),
                href: locale_prefixed_path(item.locale.as_str(), item.route.as_str()),
                x_default: false,
            })
            .collect(),
        open_graph: map_open_graph(record.open_graph, tenant_id, locale, media_port).await,
        structured_data: record.structured_data,
        fallback_source: record.fallback_source,
        template_fields: record.template_fields.values,
    }
}

async fn map_open_graph(
    record: SeoTargetOpenGraphRecord,
    tenant_id: Uuid,
    locale: &str,
    media_port: Option<&dyn MediaAssetReadPort>,
) -> SeoOpenGraph {
    SeoOpenGraph {
        title: record.title,
        description: record.description,
        kind: record.kind,
        site_name: record.site_name,
        url: record.url,
        locale: record.locale,
        images: {
            let mut images = Vec::with_capacity(record.images.len());
            for image in record.images {
                let descriptor = match (media_port, image.media_asset_id) {
                    (Some(port), Some(media_id)) => port
                        .get_image_descriptor(
                            PortContext::new(
                                tenant_id.to_string(),
                                PortActor::service("rustok-seo.image-descriptor"),
                                locale,
                                format!("seo-media-image:{media_id}"),
                            )
                            .with_deadline(Duration::from_secs(2)),
                            media_id,
                            image.alt.clone(),
                        )
                        .await
                        .ok()
                        .flatten(),
                    _ => None,
                };
                images.push(SeoImageAsset {
                    url: descriptor
                        .as_ref()
                        .map(|value| value.url.clone())
                        .unwrap_or(image.url),
                    alt: descriptor
                        .as_ref()
                        .and_then(|value| value.alt.clone())
                        .or(image.alt),
                    width: descriptor
                        .as_ref()
                        .and_then(|value| value.width)
                        .or(image.width),
                    height: descriptor
                        .as_ref()
                        .and_then(|value| value.height)
                        .or(image.height),
                    mime_type: descriptor
                        .and_then(|value| value.mime_type)
                        .or(image.mime_type),
                });
            }
            images
        },
    }
}

#[cfg(test)]
mod runtime_capability_tests {
    use std::sync::Arc;

    use rustok_outbox::{OutboxTransport, TransactionalEventBus};
    use rustok_seo_targets::SeoTargetRegistry;
    use sea_orm::Database;

    use super::SeoService;

    #[tokio::test]
    async fn media_asset_reference_without_provider_keeps_owner_image() {
        let asset_id = uuid::Uuid::new_v4();
        let image = rustok_seo_targets::SeoTargetImageRecord::from_parts(
            "/assets/hero.png",
            Some("Owner image".to_owned()),
            Some(640),
            Some(480),
            Some("image/png".to_owned()),
        )
        .unwrap()
        .with_media_asset_id(asset_id);
        let open_graph = super::map_open_graph(
            rustok_seo_targets::SeoTargetOpenGraphRecord {
                images: vec![image],
                ..Default::default()
            },
            uuid::Uuid::new_v4(),
            "en",
            None,
        )
        .await;

        assert_eq!(open_graph.images.len(), 1);
        let image = &open_graph.images[0];
        assert_eq!(image.url, "/assets/hero.png");
        assert_eq!(image.alt.as_deref(), Some("Owner image"));
        assert_eq!((image.width, image.height), (Some(640), Some(480)));
        assert_eq!(image.mime_type.as_deref(), Some("image/png"));
    }

    struct ProviderCapability;

    #[tokio::test]
    async fn target_context_keeps_the_same_injected_provider_capability() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let mut service = SeoService::new(db, bus, Arc::new(SeoTargetRegistry::default()));
        assert!(
            service
                .target_runtime()
                .runtime_extensions
                .get::<Arc<ProviderCapability>>()
                .is_none()
        );
        let capability = Arc::new(ProviderCapability);
        service.runtime_extensions.insert(capability.clone());
        let mut context = service.target_runtime();
        assert!(Arc::ptr_eq(
            context
                .runtime_extensions
                .get::<Arc<ProviderCapability>>()
                .unwrap(),
            &capability
        ));
        // A runtime snapshot may replace a binding locally without mutating the service registry.
        context
            .runtime_extensions
            .insert(Arc::new(ProviderCapability));
        assert!(Arc::ptr_eq(
            service
                .target_runtime()
                .runtime_extensions
                .get::<Arc<ProviderCapability>>()
                .unwrap(),
            &capability
        ));
    }
}
