use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use uuid::Uuid;

/// The caller must supply the tenant established by the host, not by the client.
pub(crate) async fn public_menu_channel_available(
    channels: Option<&dyn ChannelPublicModuleReadPort>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if request.tenant_id != tenant_id {
        return Ok(false);
    }
    let Some(channel_id) = request.channel_id else {
        return Ok(true);
    };
    if tenant_id.is_nil() || channel_id.is_nil() {
        return Ok(false);
    }
    let channels = channels.ok_or_else(|| {
        PortError::unavailable(
            "navigation.channel_provider_unavailable",
            "Channel availability is temporarily unavailable",
        )
    })?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("navigation"),
        request.locale.as_str(),
        request.correlation_id.as_str(),
    )
    .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
    .with_deadline(Duration::from_secs(2));

    match channels
        .is_public_module_available(
            context,
            ReadChannelPublicModule {
                channel: ChannelPublicModuleSelector::Id(channel_id),
                module_slug: "navigation".into(),
            },
        )
        .await
    {
        Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
        result => result,
    }
}

/// Evaluate Navigation's tenant and Channel gates for a native public request.
pub async fn public_menu_available_from_host(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    let channels = host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>();
    let policy = host.shared_get::<SharedModuleEffectivePolicyReader>();
    public_menu_available(policy.as_ref(), channels.as_deref(), tenant_id, request).await
}

pub(crate) async fn public_menu_available(
    policy: Option<&SharedModuleEffectivePolicyReader>,
    channels: Option<&dyn ChannelPublicModuleReadPort>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || tenant_id != request.tenant_id {
        return Ok(false);
    }
    let unavailable = || {
        PortError::unavailable(
            "navigation.module_policy_unavailable",
            "Navigation availability is temporarily unavailable",
        )
    };
    let policy = policy
        .ok_or_else(unavailable)?
        .0
        .resolve(tenant_id)
        .await
        .map_err(|_| unavailable())?;
    if !policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "navigation" && decision.enabled)
    {
        return Ok(false);
    }
    public_menu_channel_available(channels, tenant_id, request).await
}
