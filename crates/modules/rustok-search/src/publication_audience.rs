use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::search_publication::{TenantSearchPublication, TenantSearchPublicationSources};
use rustok_api::{
    PortActor, PortContext, PortError, PortErrorKind, SharedStaticModuleSettingsReader,
    is_valid_module_slug, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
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

        let policy = extensions
            .get::<SharedModuleEffectivePolicyReader>()
            .cloned()
            .ok_or_else(|| {
                PortError::unavailable(
                    "search.publication.module_policy_missing",
                    "Search publication sources require effective module policy",
                )
            })?;
        let mut registry = self.clone();
        type Active = Arc<dyn ActiveChannelSelectionPort>;
        let channel = extensions
            .get::<Option<Active>>()
            .cloned()
            .unwrap_or_else(|| extensions.get::<Active>().cloned());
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
                policy: policy.clone(),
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
    channel: Option<Arc<dyn ActiveChannelSelectionPort>>,
    policy: SharedModuleEffectivePolicyReader,
}

impl PublicationAudience {
    async fn module_enabled(&self, tenant_id: Uuid) -> Result<bool, PortError> {
        if tenant_id.is_nil() {
            return Ok(false);
        }
        let unavailable = || {
            PortError::unavailable(
                "search.publication.module_policy_unavailable",
                "Search publication module policy is unavailable",
            )
        };
        let view = tokio::time::timeout(Duration::from_secs(2), self.policy.0.resolve(tenant_id))
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        Ok(view
            .decisions
            .iter()
            .any(|decision| decision.module_slug == self.slug && decision.enabled))
    }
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
        if !self.module_enabled(tenant_id).await? {
            return Ok(false);
        }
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
        let (Some(channel_id), Some(channel_slug)) = (
            context.channel_id.filter(|id| !id.is_nil()),
            context.channel_slug.as_deref(),
        ) else {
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
        if !self.module_enabled(request.tenant_id).await? {
            return Ok(Vec::new());
        }
        let channel = self.channel.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "search.publication.channel_reader_missing",
                "Search publication requires the channel reader",
            )
        })?;
        let port_context = PortContext::new(
            request.tenant_id.to_string(),
            PortActor::service("search"),
            context.locale.clone(),
            context.correlation_id.clone(),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match tokio::time::timeout(
            Duration::from_secs(2),
            resolve_verified_active_selection(
                channel.as_ref(),
                port_context,
                request.tenant_id,
                ChannelSelection::IdAndSlug {
                    id: channel_id,
                    slug: channel_slug.into(),
                },
            ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "search.publication.channel_timeout",
                "Channel verification timed out",
            )
        })? {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind,
                    PortErrorKind::NotFound | PortErrorKind::Validation
                ) =>
            {
                return Ok(Vec::new());
            }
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
