use std::{sync::Arc, time::Duration};

use rustok_api::{
    ChannelContext, HostRuntimeContext, PLATFORM_FALLBACK_LOCALE, PortActor, PortContext,
    PortError, PortErrorKind, RequestContext,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
};
use uuid::Uuid;

/// Pages' client for the host-selected Channel public active frontend identity.
#[derive(Clone, Default)]
pub struct PagesChannelAvailability(Option<Arc<dyn ActiveChannelSelectionPort>>);

impl PagesChannelAvailability {
    pub fn from_host(host: &HostRuntimeContext) -> Self {
        Self(
            host.shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
                .unwrap_or_else(|| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>()),
        )
    }

    pub async fn for_request(
        &self,
        tenant_id: Uuid,
        request: Option<&RequestContext>,
    ) -> Result<bool, PortError> {
        self.for_request_or_selected(tenant_id, request, None).await
    }

    /// The legacy native read also accepts a host-extracted Channel context
    /// when there is no resolved request channel. Never use a browser selector.
    pub async fn for_request_or_selected(
        &self,
        tenant_id: Uuid,
        request: Option<&RequestContext>,
        selected: Option<&ChannelContext>,
    ) -> Result<bool, PortError> {
        if tenant_id.is_nil() || request.is_some_and(|request| request.tenant_id != tenant_id) {
            return Ok(false);
        }
        if selected.is_some_and(|channel| {
            channel.tenant_id != tenant_id || !channel.is_active || channel.status != "active"
        }) {
            return Ok(false);
        }
        let selector = match (request, selected) {
            (Some(request), selected) => {
                match (request.channel_id, request.channel_slug.as_deref()) {
                    (None, None) if selected.is_none() => return Ok(true),
                    (Some(id), Some(slug))
                        if selected
                            .is_none_or(|channel| channel.id == id && channel.slug == slug) =>
                    {
                        ChannelSelection::IdAndSlug {
                            id,
                            slug: slug.into(),
                        }
                    }
                    _ => return Ok(false),
                }
            }
            (None, Some(channel)) => ChannelSelection::IdAndSlug {
                id: channel.id,
                slug: channel.slug.clone(),
            },
            (None, None) => return Ok(true),
        };
        let provider = self.0.as_deref().ok_or_else(|| {
            PortError::unavailable(
                "pages.channel_provider_unavailable",
                "Pages channel availability is temporarily unavailable",
            )
        })?;
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("pages"),
            request
                .map(|request| request.locale.as_str())
                .unwrap_or(PLATFORM_FALLBACK_LOCALE),
            request
                .map(|request| request.correlation_id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match tokio::time::timeout(
            Duration::from_secs(2),
            resolve_verified_active_selection(provider, context, tenant_id, selector),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "pages.channel_timeout",
                "Pages channel verification timed out",
            )
        })? {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind,
                    PortErrorKind::NotFound | PortErrorKind::Validation
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

/// Module eligibility is a separate platform/tenant authority.
pub async fn pages_module_available_from_host(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() {
        return Ok(false);
    }
    let unavailable = || {
        PortError::unavailable(
            "pages.module_policy_unavailable",
            "Pages module availability is temporarily unavailable",
        )
    };
    let reader = host
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    let policy = tokio::time::timeout(Duration::from_secs(2), reader.0.resolve(tenant_id))
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    Ok(policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "pages" && decision.enabled))
}
