#[cfg(feature = "ssr")]
use leptos::prelude::ServerFnError;

#[cfg(feature = "ssr")]
pub(super) fn require_tenant_scope(
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
) -> Result<(), ServerFnError> {
    if auth.tenant_id == tenant.id {
        Ok(())
    } else {
        Err(ServerFnError::new("Forum admin tenant scope mismatch"))
    }
}

/// The client supplies only comparison metadata from its observed session.
/// Actual authorization and actor identity always come from the request.
#[cfg(feature = "ssr")]
pub(super) fn require_expected_session(
    auth: &rustok_api::AuthContext,
    expected_session_id: Option<&str>,
) -> Result<(), ServerFnError> {
    if auth.grant_type == "direct"
        && auth.client_id.is_none()
        && expected_session_id.is_some_and(|expected| {
            rustok_auth_ui::core::canonical_session_id(expected)
                && auth.session_id.to_string() == expected
        })
    {
        Ok(())
    } else {
        Err(ServerFnError::new("Forum admin session mismatch"))
    }
}

#[cfg(feature = "ssr")]
pub(super) fn require_permission(
    auth: &rustok_api::AuthContext,
    permission: rustok_api::Permission,
    message: &'static str,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(&auth.permissions, &[permission]) {
        Ok(())
    } else {
        Err(ServerFnError::new(message))
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn require_forum_module_enabled(
    host: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
) -> Result<(), ServerFnError> {
    match rustok_api::is_tenant_module_enabled(host.db(), tenant_id, "forum").await {
        Ok(true) => Ok(()),
        Ok(false) => Err(ServerFnError::new("Forum module is not enabled")),
        Err(error) => Err(ServerFnError::new(format!(
            "Forum module state is unavailable: {error}"
        ))),
    }
}

#[cfg(feature = "ssr")]
pub(super) fn runtime() -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_core::events::TransactionalEventBus,
    ),
    ServerFnError,
> {
    use leptos::prelude::expect_context;

    let host = expect_context::<rustok_api::HostRuntimeContext>();
    let event_bus = host
        .shared_get::<rustok_core::events::TransactionalEventBus>()
        .ok_or_else(|| {
            ServerFnError::new("Forum admin requires TransactionalEventBus in host runtime context")
        })?;
    Ok((host, event_bus))
}

/// Builds the Forum settings providers from the host runtime, so native writes apply tenant limits.
/// A host without the static settings readers fails the request instead of using defaults.
#[cfg(feature = "ssr")]
pub(super) fn forum_settings_providers(
    host: &rustok_api::HostRuntimeContext,
) -> Result<rustok_forum::ForumSettingsProviders, ServerFnError> {
    match (
        host.shared_get::<rustok_api::SharedStaticModuleSettingsReader>(),
        host.shared_get::<rustok_api::SharedStaticModuleSettingsTransactionReader>(),
    ) {
        (Some(reader), Some(transactional_reader)) => {
            Ok(rustok_forum::ForumSettingsProviders::default()
                .with_static_readers(reader, transactional_reader))
        }
        _ => Err(ServerFnError::new(
            "Forum admin requires static module settings readers in host runtime context",
        )),
    }
}

#[cfg(feature = "ssr")]
pub(super) fn parse_uuid(value: &str, field: &'static str) -> Result<uuid::Uuid, ServerFnError> {
    uuid::Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new(format!("Invalid {field}")))
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::require_expected_session;
    use rustok_api::AuthContext;
    use uuid::Uuid;

    #[test]
    fn native_admission_requires_exact_direct_session_lineage() {
        let mut auth = AuthContext {
            user_id: Uuid::from_u128(1),
            session_id: Uuid::from_u128(2),
            tenant_id: Uuid::from_u128(3),
            permissions: Vec::new(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let expected = auth.session_id.to_string();
        assert!(require_expected_session(&auth, Some(&expected)).is_ok());
        for invalid in [
            None,
            Some(""),
            Some("invalid"),
            Some("00000000-0000-0000-0000-000000000000"),
        ] {
            assert!(require_expected_session(&auth, invalid).is_err());
        }
        // Reauthentication by the same user cannot execute an old intent.
        auth.session_id = Uuid::from_u128(4);
        assert!(require_expected_session(&auth, Some(&expected)).is_err());
        auth.user_id = Uuid::from_u128(5);
        assert!(require_expected_session(&auth, Some(&expected)).is_err());
        auth.session_id = Uuid::from_u128(2);
        auth.grant_type = "authorization_code".into();
        assert!(require_expected_session(&auth, Some(&expected)).is_err());
        auth.grant_type = "client_credentials".into();
        assert!(require_expected_session(&auth, Some(&expected)).is_err());
    }
}
