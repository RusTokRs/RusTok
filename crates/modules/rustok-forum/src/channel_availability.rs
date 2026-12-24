use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
};
use uuid::Uuid;

/// Forum's client for the Channel owner's storefront identity.
#[derive(Clone, Default)]
pub struct ForumChannelAvailability(Option<Arc<dyn ActiveChannelSelectionPort>>);

impl ForumChannelAvailability {
    pub fn from_host(host: &HostRuntimeContext) -> Self {
        Self(
            host.shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
                .unwrap_or_else(|| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>()),
        )
    }

    /// A trusted request without a channel needs no Channel decision. A scoped
    /// request requires the host-selected provider and never falls back to SQL.
    pub async fn for_request(
        &self,
        tenant_id: Uuid,
        request: &RequestContext,
    ) -> Result<bool, PortError> {
        if tenant_id.is_nil() || request.tenant_id != tenant_id {
            return Ok(false);
        }
        let selector = match (request.channel_id, request.channel_slug.as_deref()) {
            (None, None) => return Ok(true),
            (Some(id), Some(slug)) => ChannelSelection::IdAndSlug {
                id,
                slug: slug.into(),
            },
            _ => return Ok(false),
        };
        let provider = self.0.as_deref().ok_or_else(|| {
            PortError::unavailable(
                "forum.channel_provider_unavailable",
                "Forum channel availability is temporarily unavailable",
            )
        })?;
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("forum"),
            request.locale.as_str(),
            request.correlation_id.as_str(),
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
                "forum.channel_timeout",
                "Channel identity verification timed out",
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
