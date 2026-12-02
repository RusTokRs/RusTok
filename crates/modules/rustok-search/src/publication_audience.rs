use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::search_publication::{TenantSearchPublication, TenantSearchPublicationSources};
use rustok_api::{
    PortActor, PortContext, PortError, PortErrorKind, SharedStaticModuleSettingsReader,
    is_valid_module_slug,
};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use rustok_core::ModuleRuntimeExtensions;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{SearchAudiencePolicyPort, SearchAudienceRegistry, SearchAudienceRequest};

impl SearchAudienceRegistry {
    /// Bind each explicit native publication contribution as a gated source.
    pub fn register_publication_sources(
        &mut self,
        db: &DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> Result<(), PortError> {
        let Some(sources) = extensions
            .get::<TenantSearchPublicationSources>()
            .map(TenantSearchPublicationSources::sources)
            .filter(|sources| !sources.is_empty())
        else {
            return Ok(());
        };
        let settings = extensions
            .get::<SharedStaticModuleSettingsReader>()
            .ok_or_else(|| {
                PortError::unavailable(
                    "search.publication.settings_reader_missing",
                    "Search publication sources require the tenant settings reader",
                )
            })?;

        let mut registry = self.clone();
        let channel = extensions
            .get::<Arc<dyn ChannelPublicModuleReadPort>>()
            .cloned();
        for source in sources {
            if !is_valid_module_slug(source.module_slug)
                || !is_valid_module_slug(source.entity_type)
            {
                return Err(PortError::invariant_violation(
                    "search.publication.invalid_source",
                    "Invalid Search publication source or entity kind",
                ));
            }
            registry.register(PublicationAudience {
                slug: source.module_slug,
                entity_type: source.entity_type,
                owner: (source.build)(db.clone(), settings.clone()),
                channel: channel.clone(),
            })?;
        }
        *self = registry;
        Ok(())
    }
}

struct PublicationAudience {
    slug: &'static str,
    entity_type: &'static str,
    owner: Arc<dyn TenantSearchPublication>,
    channel: Option<Arc<dyn ChannelPublicModuleReadPort>>,
}

#[async_trait]
impl SearchAudiencePolicyPort for PublicationAudience {
    fn source_module(&self) -> &'static str {
        self.slug
    }

    fn requires_exact_copy(&self) -> bool {
        self.owner.requires_exact_copy()
    }

    async fn public_discovery_allowed(&self, tenant_id: Uuid) -> Result<bool, PortError> {
        self.owner.public_discovery_allowed(tenant_id).await
    }

    async fn filter_eligible_candidates(
        &self,
        request: SearchAudienceRequest,
    ) -> Result<Vec<Uuid>, PortError> {
        let context = request
            .request_context
            .as_ref()
            .filter(|context| {
                !request.tenant_id.is_nil()
                    && context.tenant_id == request.tenant_id
                    && request.auth.as_ref().is_none_or(|auth| {
                        auth.tenant_id == request.tenant_id && context.user_id == Some(auth.user_id)
                    })
            })
            .ok_or_else(|| {
                PortError::forbidden(
                    "search.publication.request_context_mismatch",
                    "Search requires matching tenant and actor context",
                )
            })?;
        let Some(channel_id) = context.channel_id.filter(|id| !id.is_nil()) else {
            return Ok(Vec::new());
        };

        let candidates = request
            .candidates
            .into_iter()
            .filter(|candidate| {
                candidate.source_module == self.slug && candidate.entity_type == self.entity_type
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let channel = self.channel.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "search.publication.channel_reader_missing",
                "Search publication requires the channel reader",
            )
        })?;
        match channel
            .is_public_module_available(
                PortContext::new(
                    request.tenant_id.to_string(),
                    PortActor::service("search"),
                    context.locale.clone(),
                    context.correlation_id.clone(),
                )
                .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
                .with_deadline(Duration::from_secs(2)),
                ReadChannelPublicModule {
                    channel: ChannelPublicModuleSelector::Id(channel_id),
                    module_slug: self.slug.into(),
                },
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => return Ok(Vec::new()),
            Err(error) if error.kind == PortErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        }
        if self.owner.requires_exact_copy() {
            let copies = candidates
                .into_iter()
                .filter_map(|candidate| candidate.publication_copy)
                .filter(|copy| copy.locale == request.locale)
                .collect::<Vec<_>>();
            if copies.is_empty() {
                return Ok(Vec::new());
            }
            self.owner
                .filter_published_copies(request.tenant_id, copies)
                .await
        } else {
            let ids = candidates
                .into_iter()
                .map(|candidate| candidate.document_id)
                .collect();
            self.owner
                .filter_published_ids(request.tenant_id, ids)
                .await
        }
    }
}
