use std::sync::Arc;

use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortError, RequestContext};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

/// Check the exact live channel selected by the host; never substitute local SQL.
pub(super) async fn modules_available(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    request: &RequestContext,
    modules: &[&str],
    deadline: Instant,
) -> Result<bool, PortError> {
    check_modules(
        host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>()
            .as_deref(),
        tenant_id,
        request,
        modules,
        deadline,
    )
    .await
}

async fn check_modules(
    port: Option<&dyn ChannelPublicModuleReadPort>,
    tenant_id: Uuid,
    request: &RequestContext,
    modules: &[&str],
    deadline: Instant,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    let channel = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(true),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.trim().is_empty() => {
            ChannelPublicModuleSelector::IdAndSlug {
                id,
                slug: slug.to_owned(),
            }
        }
        _ => return Ok(false),
    };
    let port = port.ok_or_else(|| {
        PortError::unavailable(
            "product.storefront_channel_provider_unavailable",
            "Storefront channel availability is temporarily unavailable",
        )
    })?;
    let expired = || {
        PortError::timeout(
            "product.storefront_channel_timeout",
            "Storefront channel availability check ran out of time",
        )
    };
    for &module in modules {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.as_millis() == 0 {
            return Err(expired());
        }
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("product-storefront"),
            request.locale.as_str(),
            request.correlation_id.as_str(),
        )
        .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
        .with_deadline(remaining);
        let enabled = timeout_at(
            deadline,
            port.is_public_module_available(
                context,
                ReadChannelPublicModule {
                    channel: channel.clone(),
                    module_slug: module.into(),
                },
            ),
        )
        .await
        .map_err(|_| expired())??;
        if !enabled {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortErrorKind;
    use std::{sync::Mutex, time::Duration};

    struct Provider {
        tenant: Uuid,
        channel: Uuid,
        calls: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ChannelPublicModuleReadPort for Provider {
        async fn is_public_module_available(
            &self,
            context: PortContext,
            request: ReadChannelPublicModule,
        ) -> Result<bool, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor, PortActor::service("product-storefront"));
            assert_eq!(context.locale, "en");
            assert_eq!(context.correlation_id, "native-channel-test");
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_PUBLIC_MODULE_READ_CLAIM)
            );
            assert!(matches!(context.deadline_ms, Some(1..=2_000)));
            self.calls.lock().unwrap().push(request.module_slug.clone());
            Ok(request.channel
                == ChannelPublicModuleSelector::IdAndSlug {
                    id: self.channel,
                    slug: "web".into(),
                }
                && request.module_slug != "media")
        }
    }

    fn request(tenant: Uuid, channel: Uuid) -> RequestContext {
        RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: Some(channel),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "native-channel-test".into(),
        }
    }

    #[tokio::test]
    async fn native_catalog_preserves_exact_scope_and_stops_on_module_denial() {
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let request = request(tenant, channel);
        let port = Provider {
            tenant,
            channel,
            calls: Mutex::new(Vec::new()),
        };
        let deadline = || Instant::now() + Duration::from_secs(2);
        assert_eq!(
            check_modules(None, tenant, &request, &["commerce"], deadline())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable,
        );
        let partial = RequestContext {
            channel_slug: None,
            ..request.clone()
        };
        assert!(
            !check_modules(None, tenant, &partial, &["commerce"], deadline())
                .await
                .unwrap()
        );
        assert!(
            !check_modules(None, Uuid::new_v4(), &request, &["commerce"], deadline())
                .await
                .unwrap()
        );
        let unscoped = RequestContext {
            channel_id: None,
            ..partial
        };
        assert!(
            check_modules(None, tenant, &unscoped, &["commerce"], deadline())
                .await
                .unwrap()
        );

        assert!(
            check_modules(Some(&port), tenant, &request, &["commerce"], deadline())
                .await
                .unwrap()
        );
        assert!(
            !check_modules(
                Some(&port),
                tenant,
                &request,
                &["product", "media", "pricing"],
                deadline()
            )
            .await
            .unwrap()
        );
        let stale = RequestContext {
            channel_slug: Some("old-web".into()),
            ..request
        };
        assert!(
            !check_modules(Some(&port), tenant, &stale, &["product"], deadline())
                .await
                .unwrap()
        );
        assert_eq!(
            *port.calls.lock().unwrap(),
            ["commerce", "product", "media", "product"]
        );
    }

    struct UnresponsiveProvider;
    #[async_trait::async_trait]
    impl ChannelPublicModuleReadPort for UnresponsiveProvider {
        async fn is_public_module_available(
            &self,
            _: PortContext,
            _: ReadChannelPublicModule,
        ) -> Result<bool, PortError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn native_catalog_times_out_a_provider_within_the_request_budget() {
        let tenant = Uuid::new_v4();
        let request = request(tenant, Uuid::new_v4());
        let error = check_modules(
            Some(&UnresponsiveProvider),
            tenant,
            &request,
            &["commerce"],
            Instant::now() + Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Timeout);
    }
}
