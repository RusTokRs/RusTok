use std::sync::Arc;

use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortError, RequestContext};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    resolve_verified_active_selection,
};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

/// Check the exact live channel selected by the host; never substitute local SQL.
pub(super) async fn identity_available(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    request: &RequestContext,
    deadline: Instant,
) -> Result<bool, PortError> {
    check_identity(
        host.shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
            .unwrap_or_else(|| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>())
            .as_deref(),
        tenant_id,
        request,
        deadline,
    )
    .await
}

async fn check_identity(
    port: Option<&dyn ActiveChannelSelectionPort>,
    tenant_id: Uuid,
    request: &RequestContext,
    deadline: Instant,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    let channel = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(true),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.trim().is_empty() => {
            ChannelSelection::IdAndSlug {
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
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
    .with_deadline(remaining);
    match timeout_at(
        deadline,
        resolve_verified_active_selection(port, context, tenant_id, channel),
    )
    .await
    .map_err(|_| expired())?
    {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(
                error.kind,
                rustok_api::PortErrorKind::NotFound | rustok_api::PortErrorKind::Validation
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortErrorKind;
    use rustok_channel_ports::ActiveChannelSelection;
    use std::{sync::Mutex, time::Duration};

    struct Provider {
        tenant: Uuid,
        channel: Uuid,
        calls: Mutex<Vec<ChannelSelection>>,
    }

    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for Provider {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor, PortActor::service("product-storefront"));
            assert_eq!(context.locale, "en");
            assert_eq!(context.correlation_id, "native-channel-test");
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
            );
            assert!(matches!(context.deadline_ms, Some(1..=2_000)));
            self.calls.lock().unwrap().push(selector.clone());
            if selector
                != (ChannelSelection::IdAndSlug {
                    id: self.channel,
                    slug: "web".into(),
                })
            {
                return Err(PortError::not_found(
                    "channel.inactive",
                    "Channel not found",
                ));
            }
            Ok(ActiveChannelSelection {
                tenant_id: self.tenant,
                id: self.channel,
                slug: "web".into(),
            })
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
    async fn native_catalog_preserves_exact_scope_and_stops_on_identity_denial() {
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
            check_identity(None, tenant, &request, deadline())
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
            !check_identity(None, tenant, &partial, deadline())
                .await
                .unwrap()
        );
        assert!(
            !check_identity(None, Uuid::new_v4(), &request, deadline())
                .await
                .unwrap()
        );
        let unscoped = RequestContext {
            channel_id: None,
            ..partial
        };
        assert!(
            check_identity(None, tenant, &unscoped, deadline())
                .await
                .unwrap()
        );

        assert!(
            check_identity(Some(&port), tenant, &request, deadline())
                .await
                .unwrap()
        );
        let stale = RequestContext {
            channel_slug: Some("old-web".into()),
            ..request
        };
        assert!(
            !check_identity(Some(&port), tenant, &stale, deadline())
                .await
                .unwrap()
        );
        assert_eq!(
            *port.calls.lock().unwrap(),
            [
                ChannelSelection::IdAndSlug {
                    id: channel,
                    slug: "web".into()
                },
                ChannelSelection::IdAndSlug {
                    id: channel,
                    slug: "old-web".into()
                }
            ]
        );
    }

    struct UnresponsiveProvider;
    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for UnresponsiveProvider {
        async fn resolve_active_selection(
            &self,
            _: PortContext,
            _: ChannelSelection,
        ) -> Result<ActiveChannelSelection, PortError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn native_catalog_times_out_a_provider_within_the_request_budget() {
        let tenant = Uuid::new_v4();
        let request = request(tenant, Uuid::new_v4());
        let error = check_identity(
            Some(&UnresponsiveProvider),
            tenant,
            &request,
            Instant::now() + Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Timeout);
    }
}
