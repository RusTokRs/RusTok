use crate::common::access_jwt_status::AccessJwtSigningStatus;
use async_graphql::{Context, FieldError, Object, Result};
use std::fmt::Display;

use crate::context::{AuthContext, TenantContext};
use crate::services::event_delivery_control_adapter::ServerEventDeliveryControl;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::settings_service::{SettingsError, SettingsService};
use rustok_api::{
    EventDeliveryControl, HostAuthority, Permission, graphql::GraphQLError,
    has_effective_permission,
};

use super::types::{
    EmailAdminSettingsPayload, EventDeliveryConfigurationPayload,
    IggyConnectorConfigurationPayload, PlatformSettingsPayload,
};
use super::{require_host_authority, require_tenant_settings_scope};

fn graphql_settings_internal_error(message: &'static str, _error: impl Display) -> FieldError {
    tracing::error!(
        error_code = "graphql_settings_query_failed",
        operation = message,
        "GraphQL settings query failed"
    );
    <FieldError as GraphQLError>::internal_error(message)
}

fn map_platform_settings_error(error: SettingsError) -> FieldError {
    match error {
        SettingsError::InvalidCategory(_) => {
            <FieldError as GraphQLError>::bad_user_input("Invalid settings category")
        }
        SettingsError::WriteConflict => <FieldError as GraphQLError>::conflict(
            "Settings were changed concurrently; re-read the category and retry",
        ),
        SettingsError::MissingActor => <FieldError as GraphQLError>::permission_denied(
            "settings:manage required: settings changes must record an actor",
        ),
        error => graphql_settings_internal_error("Platform settings are unavailable", error),
    }
}

#[derive(Default)]
pub struct SettingsQuery;

#[Object]
impl SettingsQuery {
    /// Host-global read-only key status. This is not a switch receipt or a
    /// claim about other replicas; no secret source is accessed.
    async fn access_jwt_signing_status(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Option<AccessJwtSigningStatus>> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let runtime = ctx.data::<ServerRuntimeContext>()?;
        let Some(view) = runtime.shared_get::<rustok_auth::JwtLeaseReadiness>() else {
            return Ok(None);
        };
        let observation = view.access_signing_observation().map_err(|error| {
            graphql_settings_internal_error("Unable to read access JWT signing status", error)
        })?;
        Ok(Some(observation.into()))
    }

    /// Advisory preflight for the isolated file-based operator command.
    /// This does not reserve a grant or activate a key.
    async fn isolated_access_jwt_promotion_ready(
        &self,
        ctx: &Context<'_>,
        expected_generation: String,
        kid: String,
    ) -> Result<bool> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let generation = expected_generation
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0 && value.to_string() == expected_generation)
            .ok_or_else(|| {
                <FieldError as GraphQLError>::bad_user_input("Invalid JWT generation")
            })?;
        let runtime = ctx.data::<ServerRuntimeContext>()?;
        let Some(observation) = runtime.shared_get::<rustok_auth::JwtOperationalMetrics>() else {
            return Ok(false);
        };
        observation
            .isolated_access_promotion_ready(generation, &kid)
            .await
            .map_err(|error| {
                graphql_settings_internal_error("JWT promotion readiness is unavailable", error)
            })
    }

    /// Optional write surface for the isolated development deployment only.
    async fn dev_access_jwt_activation_available(
        &self,
        ctx: &Context<'_>,
        expected_generation: String,
        kid: String,
    ) -> Result<bool> {
        if require_host_authority(ctx, HostAuthority::Manage).is_err() {
            return Ok(false);
        }
        let Some(selection) =
            rustok_auth::AccessActivationSelection::parse(&expected_generation, kid)
        else {
            return Ok(false);
        };
        let runtime = ctx.data::<ServerRuntimeContext>()?;
        let Some(control) = runtime.shared_get::<rustok_auth::SharedAccessActivation>() else {
            return Ok(false);
        };
        Ok(control.0.prepared_for(&selection).await)
    }

    async fn iggy_connector_configuration(
        &self,
        ctx: &Context<'_>,
    ) -> Result<IggyConnectorConfigurationPayload> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let snapshot = crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::configuration(runtime_ctx)
            .await
            .map_err(|error| graphql_settings_internal_error("Unable to read Iggy connector configuration", error))?;
        Ok(snapshot.into())
    }

    /// Read the global event delivery profile. This setting applies to the whole
    /// process after a controlled restart and is never tenant-scoped.
    async fn event_delivery_configuration(
        &self,
        ctx: &Context<'_>,
    ) -> Result<EventDeliveryConfigurationPayload> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;

        let configuration = ServerEventDeliveryControl::new(runtime_ctx.clone())
            .configuration()
            .await
            .map_err(|error| {
                graphql_settings_internal_error(
                    "Unable to read event delivery configuration",
                    error,
                )
            })?;

        Ok(EventDeliveryConfigurationPayload {
            active_profile: configuration.active_profile,
            desired_profile: configuration.desired_profile,
            iggy_mode: configuration.iggy_mode,
            iggy_configured: configuration.iggy_configured,
            iggy_journal_ready: configuration.iggy_journal_ready,
            active_route_ready: configuration.active_route_ready,
            restart_required: configuration.restart_required,
        })
    }

    /// Read the active Email deployment configuration under tenant settings authority.
    async fn email_admin_settings(&self, ctx: &Context<'_>) -> Result<EmailAdminSettingsPayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        require_tenant_settings_scope(auth, tenant.id)?;
        if !tenant.matches_actor(auth) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Settings access is denied",
            ));
        }
        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read required",
            ));
        }

        let runtime = ctx.data::<ServerRuntimeContext>()?;
        Ok(crate::services::email_admin_settings::shared(runtime).into())
    }

    /// Retrieve settings for a single category.
    /// Requires `settings:read` permission from the authenticated snapshot.
    async fn platform_settings(
        &self,
        ctx: &Context<'_>,
        category: String,
    ) -> Result<PlatformSettingsPayload> {
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        require_tenant_settings_scope(auth, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read required",
            ));
        }

        let snapshot = SettingsService::get_snapshot(runtime_ctx, tenant.id, &category)
            .await
            .map_err(map_platform_settings_error)?;

        let settings = serde_json::to_string(&snapshot.settings).map_err(|error| {
            graphql_settings_internal_error("Platform settings are unavailable", error)
        })?;

        Ok(PlatformSettingsPayload {
            category,
            settings,
            schema_version: snapshot.schema_version,
        })
    }

    /// Retrieve all platform setting categories for the current tenant.
    /// Requires `settings:read` permission from the authenticated snapshot.
    async fn all_platform_settings(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<PlatformSettingsPayload>> {
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        require_tenant_settings_scope(auth, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:read required",
            ));
        }

        let categories = SettingsService::get_all_snapshots(runtime_ctx, tenant.id)
            .await
            .map_err(|error| {
                graphql_settings_internal_error("Platform settings are unavailable", error)
            })?;

        categories
            .into_iter()
            .map(|(category, snapshot)| {
                let settings = serde_json::to_string(&snapshot.settings).map_err(|error| {
                    graphql_settings_internal_error("Platform settings are unavailable", error)
                })?;
                Ok(PlatformSettingsPayload {
                    category,
                    settings,
                    schema_version: snapshot.schema_version,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{graphql_settings_internal_error, map_platform_settings_error};
    use crate::services::settings_service::SettingsError;

    #[tokio::test]
    async fn access_signing_status_requires_host_read_and_does_not_infer_a_signer() {
        use super::{AuthContext, Permission, ServerRuntimeContext, SettingsQuery};
        use async_graphql::{EmptyMutation, EmptySubscription, Schema, Value};
        use rustok_api::HostAuthorityContext;
        use uuid::Uuid;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let runtime = ServerRuntimeContext::new(db, Default::default());
        let tenant_role = AuthContext {
            user_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            permissions: vec![Permission::SETTINGS_READ, Permission::SETTINGS_MANAGE],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        };
        let schema = Schema::build(SettingsQuery, EmptyMutation, EmptySubscription)
            .data(tenant_role)
            .data(runtime.clone())
            .finish();
        let query = "{ accessJwtSigningStatus { generation signer { kid algorithm verificationOnly { kid algorithm verifyUntil } } } }";
        let denied = schema.execute(query).await;
        assert_eq!(denied.errors.len(), 1);
        assert_eq!(
            denied.errors[0]
                .extensions
                .as_ref()
                .and_then(|ext| ext.get("code")),
            Some(&Value::String("PERMISSION_DENIED".into())),
        );

        let authority = HostAuthorityContext::read(Uuid::new_v4());
        let preflight =
            r#"{ isolatedAccessJwtPromotionReady(expectedGeneration: "1", kid: "access-next") }"#;
        let denied_preflight = schema.execute(preflight).await;
        assert_eq!(denied_preflight.errors.len(), 1);
        assert_eq!(
            denied_preflight.errors[0]
                .extensions
                .as_ref()
                .and_then(|ext| ext.get("code")),
            Some(&Value::String("PERMISSION_DENIED".into())),
        );
        let missing_authority =
            crate::host_authority::with_host_authority_scope(authority, schema.execute(preflight))
                .await;
        assert!(missing_authority.errors.is_empty());
        assert_eq!(
            missing_authority.data.into_json().unwrap(),
            serde_json::json!({
                "isolatedAccessJwtPromotionReady": false
            })
        );
        let absent =
            crate::host_authority::with_host_authority_scope(authority, schema.execute(query))
                .await;
        assert!(absent.errors.is_empty(), "{:?}", absent.errors);
        assert_eq!(
            absent.data.into_json().unwrap(),
            serde_json::json!({ "accessJwtSigningStatus": null })
        );

        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let (_, auth) = rustok_auth::build_auth_config_from_document(
            "test-only-independently-provisioned-auth-root".into(),
            900,
            Default::default(),
            fixture.document(1).to_string().as_bytes(),
        )
        .unwrap();
        let (_, publisher) = auth.into_cluster_jwt(1).unwrap();
        runtime.shared_insert(publisher.lease_readiness().unwrap());

        let unleased =
            crate::host_authority::with_host_authority_scope(authority, schema.execute(query))
                .await;
        assert!(unleased.errors.is_empty(), "{:?}", unleased.errors);
        assert_eq!(
            unleased.data.into_json().unwrap(),
            serde_json::json!({
                "accessJwtSigningStatus": { "generation": "1", "signer": null }
            })
        );
    }

    #[test]
    fn invalid_settings_category_is_bad_user_input_without_echoing_input() {
        let attacker_input = "email\nDROP TABLE platform_settings";
        let error =
            map_platform_settings_error(SettingsError::InvalidCategory(attacker_input.to_string()));

        assert_eq!(error.message, "Invalid settings category");
        assert!(!error.message.contains(attacker_input));
    }

    #[test]
    fn settings_internal_error_redacts_backend_diagnostics() {
        let error = graphql_settings_internal_error(
            "Platform settings are unavailable",
            "database password=secret table=platform_settings",
        );

        assert_eq!(error.message, "Platform settings are unavailable");
        assert!(!error.message.contains("database password=secret"));
    }
}
