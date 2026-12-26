use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortError, PortErrorKind, RequestContext, StorageScope,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
};

/// The caller must supply the tenant established by the host, not by the client.
pub(crate) async fn public_menu_channel_available(
    channels: Option<&dyn ActiveChannelSelectionPort>,
    storage: StorageScope,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if !request.matches_binding(storage.for_adapter()) {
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
    let channels = channels.ok_or_else(|| {
        PortError::unavailable(
            "navigation.channel_provider_unavailable",
            "Channel availability is temporarily unavailable",
        )
    })?;
    let context = storage
        .port_context(
            PortActor::service("navigation"),
            request.locale.as_str(),
            request.correlation_id.as_str(),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(Duration::from_secs(2));

    match tokio::time::timeout(
        Duration::from_secs(2),
        resolve_verified_active_selection(channels, context, storage.for_adapter(), selector),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "navigation.channel_timeout",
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

/// Evaluate Navigation's tenant and Channel gates for a native public request.
pub async fn public_menu_available_from_host(
    host: &HostRuntimeContext,
    storage: StorageScope,
    request: &RequestContext,
) -> Result<bool, PortError> {
    let channels = host
        .shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
        .unwrap_or_else(|| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>());
    let policy = host.shared_get::<SharedModuleEffectivePolicyReader>();
    public_menu_available(policy.as_ref(), channels.as_deref(), storage, request).await
}

pub(crate) async fn public_menu_available(
    policy: Option<&SharedModuleEffectivePolicyReader>,
    channels: Option<&dyn ActiveChannelSelectionPort>,
    storage: StorageScope,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if !module_available(policy, storage, request).await? {
        return Ok(false);
    }
    public_menu_channel_available(channels, storage, request).await
}

pub(crate) async fn module_available(
    policy: Option<&SharedModuleEffectivePolicyReader>,
    storage: StorageScope,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if !request.matches_binding(storage.for_adapter()) {
        return Ok(false);
    }
    let unavailable = || {
        PortError::unavailable(
            "navigation.module_policy_unavailable",
            "Navigation availability is temporarily unavailable",
        )
    };
    policy
        .ok_or_else(unavailable)?
        .all_enabled_for(request, &["navigation"])
        .await
        .map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
    };
    use uuid::Uuid;

    struct UnresponsivePolicy;

    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for UnresponsivePolicy {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn public_menu_refuses_unresponsive_policy_even_without_channel() {
        let tenant_id = Uuid::new_v4();
        let request = RequestContext {
            tenant_id,
            user_id: None,
            channel_id: None,
            channel_slug: None,
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "menu-policy-timeout".into(),
        };
        let policy = SharedModuleEffectivePolicyReader(Arc::new(UnresponsivePolicy));
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            public_menu_available(
                Some(&policy),
                None,
                StorageScope::try_from(tenant_id).unwrap(),
                &request,
            ),
        )
        .await
        .expect("module policy must enforce its own deadline")
        .unwrap_err();
        assert_eq!(result.kind, PortErrorKind::Unavailable);
        assert_eq!(result.code, "navigation.module_policy_unavailable");
    }
}
