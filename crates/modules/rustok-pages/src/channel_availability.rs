use std::{sync::Arc, time::Duration};

use rustok_api::{
    ChannelContext, HostRuntimeContext, PLATFORM_FALLBACK_LOCALE, PortActor, PortContext,
    PortError, PortErrorKind, RequestContext,
};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use uuid::Uuid;

/// Pages' client for the host-selected Channel public module decision.
#[derive(Clone, Default)]
pub struct PagesChannelAvailability(Option<Arc<dyn ChannelPublicModuleReadPort>>);

impl PagesChannelAvailability {
    pub fn from_host(host: &HostRuntimeContext) -> Self {
        Self(host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>())
    }

    pub async fn for_request(
        &self,
        tenant_id: Uuid,
        request: Option<&RequestContext>,
        module_slug: &str,
    ) -> Result<bool, PortError> {
        self.for_request_or_selected(tenant_id, request, None, module_slug)
            .await
    }

    /// The legacy native read also accepts a host-extracted Channel context
    /// when there is no resolved request channel. Never use a browser selector.
    pub async fn for_request_or_selected(
        &self,
        tenant_id: Uuid,
        request: Option<&RequestContext>,
        selected: Option<&ChannelContext>,
        module_slug: &str,
    ) -> Result<bool, PortError> {
        if tenant_id.is_nil() || request.is_some_and(|request| request.tenant_id != tenant_id) {
            return Ok(false);
        }
        let channel_id = match (request.and_then(|request| request.channel_id), selected) {
            (Some(id), Some(channel))
                if channel.id != id || channel.tenant_id != tenant_id || !channel.is_active =>
            {
                return Ok(false);
            }
            (Some(id), _) => id,
            (None, Some(channel)) if channel.tenant_id == tenant_id && channel.is_active => {
                channel.id
            }
            (None, Some(_)) => return Ok(false),
            (None, None) => return Ok(true),
        };
        if channel_id.is_nil() {
            return Ok(false);
        }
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
        .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match provider
            .is_public_module_available(
                context,
                ReadChannelPublicModule {
                    channel: ChannelPublicModuleSelector::Id(channel_id),
                    module_slug: module_slug.into(),
                },
            )
            .await
        {
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
            result => result,
        }
    }
}
