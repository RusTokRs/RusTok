use async_graphql::{Context, ErrorExtensions, FieldError, Result};
use rustok_api::{
    PortError, RequestContext, TenantContext,
    graphql::{GraphQLError, GraphqlRuntimeInputs},
};

/// Authorization for each module is separate from the live Channel binding.
pub(super) async fn catalog_channel_identity_available(
    ctx: &Context<'_>,
    request: &RequestContext,
) -> std::result::Result<bool, PortError> {
    let tenant = ctx.data_opt::<TenantContext>().ok_or_else(|| {
        PortError::forbidden(
            "commerce.catalog_tenant_required",
            "Storefront tenant is unavailable",
        )
    })?;
    let host = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .map(|inputs| inputs.host());
    crate::storefront_channel::public_channel_identity_available(host, tenant.id, request).await
}

pub(super) async fn require_catalog_channel_enabled(ctx: &Context<'_>) -> Result<()> {
    let Some(request) = ctx.data_opt::<RequestContext>() else {
        return Ok(());
    };
    let enabled = catalog_channel_identity_available(ctx, request)
        .await
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind, "Commerce catalog channel admission failed");
            <FieldError as GraphQLError>::internal_error(
                "Commerce availability could not be verified",
            )
        })?;
    if enabled {
        return Ok(());
    }
    Err(
        async_graphql::Error::new("The current storefront channel is unavailable")
            .extend_with(|_, extensions| extensions.set("code", "MODULE_NOT_ENABLED")),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema, Value};
    use rustok_api::{
        HostRuntimeContext, ModuleEffectivePolicyDecisionView,
        ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, PortActor, PortContext,
        module_policy::{
            ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
            SharedModuleEffectivePolicyReader,
        },
    };
    use rustok_channel_ports::{
        ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
        ChannelSelection,
    };
    use uuid::Uuid;

    use super::*;

    struct ProductAvailable;
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for ProductAvailable {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
        {
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "product".into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                    denial_reasons: Vec::new(),
                    policy_revision: "test".into(),
                }],
            })
        }
    }

    struct Channel {
        tenant: Uuid,
        id: Uuid,
        answer: std::result::Result<bool, PortError>,
    }

    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for Channel {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> std::result::Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.actor, PortActor::service("commerce"));
            assert_eq!(context.locale, "en");
            assert_eq!(context.correlation_id, "catalog-channel-test");
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
            );
            assert_eq!(context.deadline_ms, Some(2_000));
            assert_eq!(
                selector,
                ChannelSelection::IdAndSlug {
                    id: self.id,
                    slug: "web".into(),
                }
            );
            if self.answer.clone()? {
                Ok(ActiveChannelSelection {
                    tenant_id: self.tenant,
                    id: self.id,
                    slug: "web".into(),
                })
            } else {
                Err(PortError::not_found("channel.inactive", "Inactive channel"))
            }
        }
    }

    #[tokio::test]
    async fn catalog_graphql_refuses_channel_denials_before_reading_any_catalog_tables() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let request = RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: Some(channel),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "catalog-channel-test".into(),
        };

        for (answer, expected) in [
            (
                Some(Ok(false)),
                "The current storefront channel is unavailable",
            ),
            (None, "Commerce availability could not be verified"),
            (
                Some(Err(PortError::unavailable(
                    "channel.down",
                    "private backend details",
                ))),
                "Commerce availability could not be verified",
            ),
        ] {
            let mut host = HostRuntimeContext::new(db.clone()).with_shared_value(
                SharedModuleEffectivePolicyReader(Arc::new(ProductAvailable)),
            );
            if let Some(answer) = answer {
                let port: Arc<dyn ActiveChannelSelectionPort> = Arc::new(Channel {
                    tenant,
                    id: channel,
                    answer,
                });
                host = host.with_shared_value(port);
            }
            let schema = Schema::build(
                super::super::CommerceQuery::default(),
                EmptyMutation,
                EmptySubscription,
            )
            .data(GraphqlRuntimeInputs::new(host))
            .data(TenantContext {
                id: tenant,
                name: "Test".into(),
                slug: "test".into(),
                domain: None,
                settings: Default::default(),
                default_locale: "en".into(),
                is_active: true,
            })
            .finish();
            for document in [
                "{ storefrontProducts { total } }",
                "{ storefrontProduct(handle: \"some-product\") { id } }",
            ] {
                let result = schema
                    .execute(Request::new(document).data(request.clone()))
                    .await;
                assert_eq!(result.errors.len(), 1);
                assert_eq!(result.errors[0].message, expected);
                if expected.contains("channel is unavailable") {
                    assert_eq!(
                        result.errors[0]
                            .extensions
                            .as_ref()
                            .and_then(|ext| ext.get("code")),
                        Some(&Value::from("MODULE_NOT_ENABLED")),
                    );
                }
            }
        }
    }
}
