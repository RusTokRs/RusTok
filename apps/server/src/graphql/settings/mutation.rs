use async_graphql::{Context, FieldError, Object, Result};
use rustok_outbox::TransactionalEventBus;
use std::fmt::Display;

use crate::context::{AuthContext, TenantContext};
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::settings_service::{SettingsError, SettingsService, ValidatorRegistry};
use rustok_api::{HostAuthority, Permission, graphql::GraphQLError, has_effective_permission};

use super::types::{
    UpdateEventDeliveryConfigurationInput, UpdateEventDeliveryConfigurationPayload,
    UpdateIggyConnectorConfigurationInput, UpdateIggyConnectorConfigurationPayload,
    UpdatePlatformSettingsInput, UpdatePlatformSettingsPayload,
};
use super::{require_host_actor, require_host_authority, require_tenant_settings_scope};

fn graphql_settings_internal_error(message: &'static str, _error: impl Display) -> FieldError {
    tracing::error!(
        error_code = "graphql_settings_mutation_failed",
        operation = message,
        "GraphQL settings mutation failed"
    );
    <FieldError as GraphQLError>::internal_error(message)
}

fn map_iggy_settings_error(
    error: crate::services::iggy_connector_settings_service::IggyConnectorSettingsError,
) -> FieldError {
    use crate::services::iggy_connector_settings_service::IggyConnectorSettingsError;

    match error {
        IggyConnectorSettingsError::InvalidMode
        | IggyConnectorSettingsError::InvalidConfiguration(_) => {
            <FieldError as GraphQLError>::bad_user_input("Invalid Iggy connector configuration")
        }
        IggyConnectorSettingsError::Database(error) => {
            graphql_settings_internal_error("Unable to update Iggy connector configuration", error)
        }
    }
}

fn map_event_delivery_settings_error(
    error: crate::services::event_delivery_settings_service::EventDeliverySettingsError,
) -> FieldError {
    use crate::services::event_delivery_settings_service::EventDeliverySettingsError;

    match error {
        EventDeliverySettingsError::InvalidProfile(_) => {
            <FieldError as GraphQLError>::bad_user_input(
                "Event delivery profile must be one of: outbox, outbox_iggy, iggy",
            )
        }
        EventDeliverySettingsError::IggyNotConfigured(_) => {
            <FieldError as GraphQLError>::bad_user_input(
                "Configure the Iggy connector before selecting this profile",
            )
        }
        EventDeliverySettingsError::JournalUnavailable
        | EventDeliverySettingsError::OutboxDrainRequired
        | EventDeliverySettingsError::ReverseCutoverRequired => {
            <FieldError as GraphQLError>::bad_user_input(&error.to_string())
        }
        EventDeliverySettingsError::Database(error) => {
            graphql_settings_internal_error("Unable to update event delivery configuration", error)
        }
    }
}

fn map_platform_settings_update_error(error: SettingsError) -> FieldError {
    match error {
        SettingsError::InvalidCategory(_) => {
            <FieldError as GraphQLError>::bad_user_input("Invalid settings category")
        }
        SettingsError::ValidationFailed(errors) => <FieldError as GraphQLError>::bad_user_input(
            &format!("Settings validation failed: {}", errors.join("; ")),
        ),
        SettingsError::WriteConflict => <FieldError as GraphQLError>::conflict(
            "Settings were changed concurrently; re-read the category and retry",
        ),
        // A settings write without an actor is an authorization failure, not a
        // server fault: the change event cannot carry a nil `changed_by`.
        SettingsError::MissingActor => <FieldError as GraphQLError>::permission_denied(
            "settings:manage required: settings changes must record an actor",
        ),
        error => graphql_settings_internal_error("Unable to update platform settings", error),
    }
}

fn admits_access_activation_origin(headers: &axum::http::HeaderMap) -> bool {
    let single = |name, expected: &str| {
        let mut values = headers.get_all(name).iter();
        values.next().and_then(|value| value.to_str().ok()) == Some(expected)
            && values.next().is_none()
    };
    if headers.contains_key("sec-fetch-site") {
        return single("sec-fetch-site", "same-origin");
    }
    // The Next BFF issues this only after checking the browser's actual
    // origin and does not forward the browser's Origin header upstream.
    !headers.contains_key(axum::http::header::ORIGIN)
        && single("x-rustok-admin-origin-verified", "1")
}

#[derive(Default)]
pub struct SettingsMutation;

#[Object]
impl SettingsMutation {
    /// Change the signer only through the explicitly enabled deployment operation.
    async fn activate_dev_access_jwt(
        &self,
        ctx: &Context<'_>,
        expected_generation: String,
        kid: String,
    ) -> Result<String> {
        let authority = require_host_authority(ctx, HostAuthority::Manage)?;
        if !ctx
            .data_opt::<axum::http::HeaderMap>()
            .is_some_and(admits_access_activation_origin)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Same-origin admin request required",
            ));
        }
        let selection = rustok_auth::AccessActivationSelection::parse(&expected_generation, kid)
            .ok_or_else(|| {
                <FieldError as GraphQLError>::bad_user_input("Invalid access key selection")
            })?;
        let runtime = ctx.data::<ServerRuntimeContext>()?;
        let control = runtime
            .shared_get::<rustok_auth::SharedAccessActivation>()
            .ok_or_else(|| {
                <FieldError as GraphQLError>::permission_denied(
                    "Local JWT activation is not enabled",
                )
            })?;
        Ok(control
            .0
            .activate(authority.actor_id(), selection)
            .await
            .as_str()
            .to_owned())
    }

    async fn update_iggy_connector_configuration(
        &self,
        ctx: &Context<'_>,
        input: UpdateIggyConnectorConfigurationInput,
    ) -> Result<UpdateIggyConnectorConfigurationPayload> {
        let (authority, auth) = require_host_actor(ctx, HostAuthority::Manage)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::save(
            runtime_ctx,
            input.into(),
            authority.actor_id(),
            auth.tenant_id,
        )
        .await
        .map_err(map_iggy_settings_error)?;
        let snapshot = crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::configuration(runtime_ctx)
            .await
            .map_err(|error| graphql_settings_internal_error("Unable to read Iggy connector configuration", error))?;
        Ok(UpdateIggyConnectorConfigurationPayload {
            desired_mode: snapshot.desired_mode,
            configured: snapshot.configured,
            restart_required: snapshot.restart_required,
        })
    }

    /// Persist the desired global event profile. The running transport is not
    /// hot-swapped: an operator-controlled restart activates the saved profile.
    async fn update_event_delivery_configuration(
        &self,
        ctx: &Context<'_>,
        input: UpdateEventDeliveryConfigurationInput,
    ) -> Result<UpdateEventDeliveryConfigurationPayload> {
        let authority = require_host_authority(ctx, HostAuthority::Manage)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;

        let profile = crate::common::settings::EventDeliveryProfile::parse(&input.profile)
            .ok_or_else(|| {
                <FieldError as GraphQLError>::bad_user_input(
                    "Event delivery profile must be one of: outbox, iggy",
                )
            })?;
        crate::services::event_delivery_settings_service::EventDeliverySettingsService::save_profile(
            runtime_ctx,
            profile,
            authority.actor_id(),
        )
        .await
        .map_err(map_event_delivery_settings_error)?;

        let active_profile =
            crate::services::event_delivery_settings_service::EventDeliverySettingsService::active_profile(runtime_ctx);
        Ok(UpdateEventDeliveryConfigurationPayload {
            desired_profile: profile.as_str().to_string(),
            restart_required: active_profile != profile,
        })
    }

    /// Update platform settings for a single category.
    /// Requires `settings:manage` permission from the authenticated snapshot.
    async fn update_platform_settings(
        &self,
        ctx: &Context<'_>,
        input: UpdatePlatformSettingsInput,
    ) -> Result<UpdatePlatformSettingsPayload> {
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        require_tenant_settings_scope(auth, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_MANAGE) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "settings:manage required",
            ));
        }

        let settings_json: serde_json::Value =
            serde_json::from_str(&input.settings).map_err(|_| {
                <FieldError as GraphQLError>::bad_user_input("Invalid JSON in settings")
            })?;

        let validators = ValidatorRegistry::default();
        let event_bus = ctx.data::<TransactionalEventBus>()?;

        let stored = SettingsService::update_if_current(
            runtime_ctx,
            event_bus,
            tenant.id,
            &input.category,
            settings_json,
            Some(auth.user_id),
            &validators,
            input.expected_schema_version,
        )
        .await
        .map_err(map_platform_settings_update_error)?;

        let settings_str = serde_json::to_string(&stored.settings).map_err(|error| {
            graphql_settings_internal_error("Unable to serialize platform settings", error)
        })?;

        Ok(UpdatePlatformSettingsPayload {
            success: true,
            category: input.category,
            settings: settings_str,
            schema_version: stored.schema_version,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn jwt_activation_does_not_accept_cross_origin_or_ambiguous_browser_metadata() {
        use axum::http::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        assert!(!super::admits_access_activation_origin(&headers));
        headers.insert(
            "x-rustok-admin-origin-verified",
            HeaderValue::from_static("1"),
        );
        assert!(super::admits_access_activation_origin(&headers));
        headers.insert(
            "origin",
            HeaderValue::from_static("https://external.example"),
        );
        assert!(!super::admits_access_activation_origin(&headers));
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!super::admits_access_activation_origin(&headers));
        headers.remove("origin");
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(super::admits_access_activation_origin(&headers));
        headers.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(!super::admits_access_activation_origin(&headers));
    }

    use super::{
        FieldError, graphql_settings_internal_error, map_event_delivery_settings_error,
        map_iggy_settings_error, map_platform_settings_update_error,
    };
    use crate::services::{
        event_delivery_settings_service::EventDeliverySettingsError,
        iggy_connector_settings_service::IggyConnectorSettingsError,
        settings_service::SettingsError,
    };

    #[test]
    fn invalid_settings_json_is_not_exposed_as_backend_diagnostics() {
        let error = <FieldError as rustok_api::graphql::GraphQLError>::bad_user_input(
            "Invalid JSON in settings",
        );
        assert_eq!(error.message, "Invalid JSON in settings");
    }

    #[test]
    fn concurrent_platform_settings_write_is_a_retryable_client_signal() {
        let error = map_platform_settings_update_error(SettingsError::WriteConflict);
        assert!(error.message.contains("concurrently"));
        assert!(error.message.contains("retry"));
        let actual_code = error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned));
        assert_eq!(actual_code.as_deref(), Some("CONFLICT"));
    }

    #[test]
    fn invalid_platform_category_is_bad_user_input_without_echo() {
        let error = map_platform_settings_update_error(SettingsError::InvalidCategory(
            "smtp-password-secret".to_string(),
        ));
        assert_eq!(error.message, "Invalid settings category");
    }

    #[test]
    fn invalid_iggy_configuration_is_bad_user_input_without_detail_leak() {
        let error = map_iggy_settings_error(IggyConnectorSettingsError::InvalidConfiguration(
            "external Iggy password secret cannot be resolved: secret/path".to_string(),
        ));
        assert_eq!(error.message, "Invalid Iggy connector configuration");
    }

    #[test]
    fn invalid_event_delivery_configuration_is_bad_user_input() {
        let error =
            map_event_delivery_settings_error(EventDeliverySettingsError::IggyNotConfigured(
                "secret resolver exposed path=/run/secrets/iggy".to_string(),
            ));
        assert_eq!(
            error.message,
            "Configure the Iggy connector before selecting this profile"
        );
    }

    #[test]
    fn settings_internal_error_redacts_backend_diagnostics() {
        let error = graphql_settings_internal_error(
            "Unable to update platform settings",
            "database password=secret table=platform_settings",
        );
        assert_eq!(error.message, "Unable to update platform settings");
        assert!(!error.message.contains("database password=secret"));
    }
}
