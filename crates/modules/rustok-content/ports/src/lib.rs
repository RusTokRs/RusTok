//! Port for public route resolution.
//!
//! `rustok-content-ports` defines the contract and owns no route tables. Blog and
//! Forum own their routes and redirects, and `rustok-content-orchestration`
//! implements this port by dispatching on the route namespace. Consumers (SEO,
//! storefront, GraphQL) receive the port through injection and never query
//! owner tables directly.

use async_trait::async_trait;
use uuid::Uuid;

use rustok_api::{PortError, locale::normalize_locale_code};

pub type ContentRouteResult<T> = Result<T, PortError>;

/// Result of resolving a public route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedContentRoute {
    pub target_kind: String,
    pub target_id: Uuid,
    pub locale: String,
    pub matched_url: String,
    pub canonical_url: String,
    pub redirect_required: bool,
}

impl ResolvedContentRoute {
    /// The requested locale may fall back to an admitted owner locale; the
    /// matched route identity and redirect direction must nevertheless be exact.
    pub fn validate_for_route(&self, route: &str) -> ContentRouteResult<()> {
        let requested = normalize_route(route)?;
        let invalid = || {
            PortError::invariant_violation(
                "content.route_projection_invalid",
                "Canonical route provider returned an invalid route projection",
            )
        };
        if self.target_id.is_nil()
            || self.target_kind.is_empty()
            || self.target_kind.len() > 128
            || self
                .target_kind
                .chars()
                .any(|value| value.is_whitespace() || value.is_control())
            || self.locale.len() > 32
            || normalize_locale_code(&self.locale).is_none()
            || self.matched_url != requested
            || normalize_route(&self.canonical_url).map_err(|_| invalid())? != self.canonical_url
            || self.redirect_required != (self.canonical_url != self.matched_url)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
pub trait CanonicalRouteResolver: Send + Sync {
    /// Resolves `route` for `locale` within `tenant_id`.
    ///
    /// Returns `Ok(None)` when no owner recognises the route or the target is
    /// missing. Owner-table errors are returned as `Err` and never fall back to
    /// another owner.
    async fn resolve_route(
        &self,
        tenant_id: Uuid,
        locale: &str,
        route: &str,
    ) -> ContentRouteResult<Option<ResolvedContentRoute>>;
}

/// Validates the shape shared by every public route key. Owners apply their own
/// namespace checks on top of this.
pub fn normalize_route(route: &str) -> ContentRouteResult<String> {
    let route = route.trim();
    if route.is_empty() {
        return Err(PortError::validation(
            "content.route_invalid",
            "route must not be empty",
        ));
    }
    if route.len() > 512 {
        return Err(PortError::validation(
            "content.route_invalid",
            "route must be <= 512 chars",
        ));
    }
    if !route.starts_with('/') {
        return Err(PortError::validation(
            "content.route_invalid",
            "route must start with `/`",
        ));
    }
    if route.starts_with("//")
        || route.contains('\\')
        || route
            .chars()
            .any(|value| value.is_whitespace() || value.is_control())
        || route.contains("://")
    {
        return Err(PortError::validation(
            "content.route_invalid",
            "route must be a relative path without whitespace or scheme",
        ));
    }
    Ok(route.to_string())
}

/// Runtime-extension wrapper that carries the injected resolver to consumers
/// (SEO, storefront, GraphQL). Typed wrappers keep the lookup key unambiguous.
#[derive(Clone)]
pub struct SharedCanonicalRouteResolver(pub std::sync::Arc<dyn CanonicalRouteResolver>);

impl std::fmt::Debug for SharedCanonicalRouteResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedCanonicalRouteResolver").finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_route() {
        assert_eq!(normalize_route("/blog/my-post").unwrap(), "/blog/my-post");
        assert_eq!(
            normalize_route("  /forum/topics/123  ").unwrap(),
            "/forum/topics/123"
        );
    }

    #[test]
    fn validates_exact_projection_and_redirect_direction() {
        let mut result = ResolvedContentRoute {
            target_kind: "blog_post".into(),
            target_id: Uuid::from_u128(1),
            locale: "en".into(),
            matched_url: "/old".into(),
            canonical_url: "/new".into(),
            redirect_required: true,
        };
        assert!(result.validate_for_route(" /old ").is_ok());
        assert!(result.validate_for_route("/different").is_err());
        result.canonical_url = "//external.test".into();
        assert!(result.validate_for_route("/old").is_err());
        result.canonical_url = "/old".into();
        assert!(result.validate_for_route("/old").is_err());
        result.redirect_required = false;
        assert!(result.validate_for_route("/old").is_ok());
        result.target_id = Uuid::nil();
        assert!(result.validate_for_route("/old").is_err());
    }

    #[test]
    fn rejects_invalid_routes() {
        assert!(normalize_route("").is_err());
        assert!(normalize_route("   ").is_err());
        assert!(normalize_route("relative/no-leading-slash").is_err());
        assert!(normalize_route("/has whitespace").is_err());
        assert!(normalize_route("https://example.com/blog").is_err());
        assert!(normalize_route("//example.com/blog").is_err());
        assert!(normalize_route("/\\example.com/blog").is_err());
        assert!(normalize_route("/route\0").is_err());
        let too_long = format!("/{}", "a".repeat(513));
        assert!(normalize_route(&too_long).is_err());
    }
}
