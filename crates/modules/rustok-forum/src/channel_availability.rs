use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use uuid::Uuid;

/// Forum's client for the Channel owner's storefront module decision.
#[derive(Clone, Default)]
pub struct ForumChannelAvailability(Option<Arc<dyn ChannelPublicModuleReadPort>>);

impl ForumChannelAvailability {
    pub fn from_host(host: &HostRuntimeContext) -> Self {
        Self(host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>())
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
        let Some(channel_id) = request.channel_id else {
            return Ok(true);
        };
        if channel_id.is_nil() {
            return Ok(false);
        }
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
        .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match provider
            .is_public_module_available(
                context,
                ReadChannelPublicModule {
                    channel: ChannelPublicModuleSelector::Id(channel_id),
                    module_slug: "forum".into(),
                },
            )
            .await
        {
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
            result => result,
        }
    }
}
