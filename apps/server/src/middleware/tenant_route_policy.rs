#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum TenantRouteScope {
    TenantBound,
    GlobalOperator,
    SelfResolvingHandshake,
}

fn path_is_or_descendant(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

pub(crate) fn tenant_route_scope(path: &str) -> TenantRouteScope {
    let normalized = path
        .strip_suffix('/')
        .filter(|p| !p.is_empty())
        .unwrap_or(path);

    if normalized == "/api/graphql/ws" {
        return TenantRouteScope::SelfResolvingHandshake;
    }

    if matches!(
        normalized,
        rustok_api::context::LoginTenant::PATH
            | crate::controllers::artifact_initial_admission::PLATFORM_PATH
            | crate::controllers::artifact_initial_admission::PLATFORM_PREVIEW_PATH
            | crate::controllers::artifact_platform_lifecycle::INVENTORY_PATH
            | crate::controllers::artifact_platform_lifecycle::START_PATH
            | crate::controllers::artifact_platform_lifecycle::CHECKPOINT_PATH
            | crate::controllers::artifact_platform_lifecycle::ROLLBACK_PATH
            | crate::controllers::artifact_platform_lifecycle::FINALIZE_PATH
            | crate::controllers::artifact_platform_lifecycle::DEACTIVATE_PATH
            | crate::controllers::artifact_platform_lifecycle::UNINSTALL_PATH
            | "/metrics"
            | "/api/openapi.json"
            | "/api/openapi.yaml"
            | "/.well-known/openid-configuration"
            | "/.well-known/oauth-authorization-server"
    ) || normalized == "/api/graphql/schema.graphql"
        || path_is_or_descendant(normalized, "/api/install")
        || path_is_or_descendant(normalized, crate::controllers::tenant_operator::PATH)
        || path_is_or_descendant(normalized, "/catalog")
        || registry_route_is_global(normalized)
        || path_is_or_descendant(normalized, "/health")
    {
        TenantRouteScope::GlobalOperator
    } else {
        TenantRouteScope::TenantBound
    }
}

fn registry_route_is_global(path: &str) -> bool {
    const REGISTRY_ROOT: &str = "/v2/catalog";
    const TENANT_SCOPED_PLATFORM_BUILD_SUFFIX: &str = "/platform-build-stage";

    path_is_or_descendant(path, REGISTRY_ROOT)
        && !path.ends_with(TENANT_SCOPED_PLATFORM_BUILD_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_discovery_does_not_exempt_other_auth_routes() {
        assert_eq!(
            tenant_route_scope("/api/auth/login-options"),
            TenantRouteScope::GlobalOperator
        );
        for path in [
            "/api/auth/login-options/extra",
            "/api/auth/login-options-extra",
            "/api/auth/session/login",
        ] {
            assert_eq!(tenant_route_scope(path), TenantRouteScope::TenantBound);
        }
    }

    #[test]
    fn artifact_initial_admission_requires_routed_tenant() {
        for path in [
            "/api/modules/artifact-admission",
            "/api/modules/artifact-admission/preview",
        ] {
            assert_eq!(tenant_route_scope(path), TenantRouteScope::TenantBound);
        }
    }

    #[test]
    fn artifact_initial_admission_platform_is_exact_global_route() {
        for path in [
            crate::controllers::artifact_initial_admission::PLATFORM_PATH,
            crate::controllers::artifact_initial_admission::PLATFORM_PREVIEW_PATH,
        ] {
            assert_eq!(tenant_route_scope(path), TenantRouteScope::GlobalOperator);
            assert_eq!(
                tenant_route_scope(&format!("{path}/extra")),
                TenantRouteScope::TenantBound
            );
        }
    }

    #[test]
    fn platform_artifact_lifecycle_routes_are_exact_global_paths() {
        use crate::controllers::artifact_platform_lifecycle::*;
        for path in [
            INVENTORY_PATH,
            START_PATH,
            CHECKPOINT_PATH,
            ROLLBACK_PATH,
            FINALIZE_PATH,
            DEACTIVATE_PATH,
            UNINSTALL_PATH,
        ] {
            assert_eq!(tenant_route_scope(path), TenantRouteScope::GlobalOperator);
            assert_eq!(
                tenant_route_scope(&format!("{path}/extra")),
                TenantRouteScope::TenantBound
            );
        }
    }

    #[test]
    fn route_policy_distinguishes_global_and_self_resolving_surfaces() {
        assert_eq!(
            tenant_route_scope("/api/operator/tenants"),
            TenantRouteScope::GlobalOperator,
        );
        assert_eq!(
            tenant_route_scope("/api/operator/tenants/tenant-id/active"),
            TenantRouteScope::GlobalOperator,
        );
        assert_eq!(
            tenant_route_scope("/api/operator/tenants-extra"),
            TenantRouteScope::TenantBound,
        );
        assert_eq!(
            tenant_route_scope("/metrics"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/.well-known/openid-configuration"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/.well-known/oauth-authorization-server"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope(crate::controllers::jwt_access_status::PATH),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/healthcare"),
            TenantRouteScope::TenantBound
        );
        assert_eq!(
            tenant_route_scope("/api/graphql/ws"),
            TenantRouteScope::SelfResolvingHandshake
        );
        assert_eq!(
            tenant_route_scope("/api/graphql"),
            TenantRouteScope::TenantBound
        );
        assert_eq!(
            tenant_route_scope("/api/modules/artifact-security"),
            TenantRouteScope::TenantBound
        );
        assert_eq!(
            tenant_route_scope("/catalog/modules"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/v2/catalog/publish"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/v2/catalog/runner/claim"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/v2/catalog/publish/request-1/platform-build-stage"),
            TenantRouteScope::TenantBound
        );
    }

    #[test]
    fn route_policy_normalizes_trailing_slashes() {
        assert_eq!(
            tenant_route_scope("/metrics/"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/api/openapi.json/"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/health/"),
            TenantRouteScope::GlobalOperator
        );
        assert_eq!(
            tenant_route_scope("/api/graphql/ws/"),
            TenantRouteScope::SelfResolvingHandshake
        );
    }
}
